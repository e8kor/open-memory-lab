//! In-memory doubles for every port: the contract suites in
//! `oml-port-contracts` run against these first, and a real adapter passes
//! the identical suite (workspace-plan.md M1 build order, step 2).
//!
//! The doubles are deterministic — fixed clock, counting id generator — so
//! every test chain is reproducible byte for byte.

use oml_domain::similar::Fingerprint;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use ed25519_dalek::{Signature, Signer as _, SigningKey, VerifyingKey};
use serde_json::Value;
use uuid::Uuid;

use oml_domain::access::{Covers, Grant, KeyDenial};
use oml_domain::budget::{hit_order, steering_order};
use oml_domain::name::{Name, NamedKind, Naming, UNIVERSE};
use oml_domain::oauth::{
    CACHED_DOCUMENTS_MAX, ConnectionAct, ConnectionState, KeyState, RefreshDecision, RevokedCause,
    TokenKind, UNUSED_REGISTRATION_SECONDS, UNUSED_REGISTRATIONS_MAX, cache_lifetime,
    connection_transition,
};
use oml_domain::vocab_edges::EdgeState;
use oml_domain::{
    ChainHead, EventTime, MemoryKind, MemoryStatus, Role, Sha256Hash, SignedEnvelope, UsedBy,
    WorkspaceStatus, event_types, ratifier_is_proposer,
};

use crate::ports::Retriever;
use crate::ports::{
    AdmissionEnvelope, ClientDocumentFetcher, Clock, CommitReceipt, CommitRequest, ConnectionStore,
    DocumentFetchFailure, FetchedDocument, HandleSealer, IdGen, IdempotencyClaim, IdempotencyPut,
    IdempotencyRecord, IdempotencyScope, JournalStore, KeyringError, KeyringStore, MetadataFold,
    OutboxRow, ScanOutcome, Scanner, SignInExchange, Signer, StoreError, SubjectRow, TailEvent,
    TailScan, WebStore, claim_subject,
};
use crate::search::{
    Candidate, CandidateScope, MatchMode, RetrievalQuery, Retrieved, RetrieverKind,
};
use crate::types::{
    AdminSearch, AdminState, AuthorizationRecord, BriefEdgeRecord, ClaimEdgePosition,
    ClaimEdgeRecord, ClaimEdgeSelection, ClaimKeyState, ClientDescription, ClientKind,
    ConnectCodeRecord, ConnectGrant, ConnectOutcome, ConnectionRecord, Credential, Crew,
    CrewRecord, DenialRecord, DocumentCaching, GrantRecord, HIT_KINDS, HeldFilter, HeldRow,
    INSTRUCTION_HIT_KINDS, KeyAccess, KeyRecord, KeyReferences, KindFields, ListingFilter,
    ListingPosition, ListingScope, MemoryRecord, NamedRef, OAuthClientRecord, PROVIDER_TENANT,
    PersonReviewer, PinOutcome, ProviderAnswer, ProviderFailure, QueueDepth, RefreshFacts,
    RefreshOutcome, ReviewLane, SIMILAR_KINDS, SourceCheck, SweepReport, TenantRow, TokenPair,
    TokenRecord, TransitionRecord, TransitionState, UnnamedRows, WebEntry, WebSessionRecord,
    WorkspaceRecord, WorkspaceRef,
};
use oml_domain::web::Provider;

/// The states whose versions hold their `claim_key` and their ordinal
/// (postgres-schema.md `memories_claim_version`; ADR-0025 d18).
const LIVE: [MemoryStatus; 3] = [
    MemoryStatus::Held,
    MemoryStatus::Promoted,
    MemoryStatus::Demoted,
];

/// Whether recall may serve `m` at all: a promoted served tip that is not a
/// retirement version, so no version of a retired claim qualifies
/// (retrieval.md, the recall-ordering contract; ADR-0025 d8, d11).
fn served_tip(m: &MemoryRecord) -> bool {
    m.status == MemoryStatus::Promoted && m.is_tip && !m.retirement
}

/// Whether `m` was its claim's tip at `as_of` and is promoted today
/// (ADR-0059 d15, d16, d22): promoted at or before the instant, with no
/// later version of its `workspace_id` and `claim_key` promoted at or
/// before it, in any state today but `demoted`.
fn tip_at(state: &TenantState, m: &MemoryRecord, as_of: &EventTime) -> bool {
    let promoted_by = |r: &MemoryRecord| {
        r.status != MemoryStatus::Demoted
            && r.promoted_at
                .as_ref()
                .is_some_and(|at| at.as_str() <= as_of.as_str())
    };
    // Today's tip promoted by the instant was the tip then: it is the
    // greatest non-demoted version promoted by any instant since its own
    // promotion (ADR-0059 d22), as PostgreSQL's `tip_at_sql` reads it.
    m.status == MemoryStatus::Promoted
        && promoted_by(m)
        && (m.is_tip
            || !state
                .by_workspace
                .get(&m.workspace_id)
                .into_iter()
                .flatten()
                .filter_map(|id| state.memories.get(id))
                .any(|r| r.claim_key == m.claim_key && r.version > m.version && promoted_by(r)))
}

/// Whether `m` existed at `as_of`: its submission was recorded by then.
fn recorded_by(m: &MemoryRecord, as_of: &EventTime) -> bool {
    m.created_at.as_str() <= as_of.as_str()
}

/// The distinct lower-cased alphanumeric words of `text`: this store's
/// stand-in for the `simple` text-search configuration, which stems
/// nothing (retrieval.md, text handling).
fn words(text: &str) -> BTreeSet<String> {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_lowercase)
        .collect()
}

/// The text a row is searched by: its body, and for a skill its name and
/// description before it, as migration 0062's vector fold reads them
/// (ADR-0092 d3, d12 reading 1).
fn searched_text(m: &MemoryRecord) -> std::borrow::Cow<'_, str> {
    match m.kind_fields.as_deref() {
        Some(KindFields::Skill { name, description }) => {
            std::borrow::Cow::Owned(format!("{name} {description} {}", m.body))
        }
        _ => std::borrow::Cow::Borrowed(m.body.as_str()),
    }
}

/// The keyword retrievers over `rows`, with PostgreSQL's semantics on the
/// `simple` index for plain words (ADR-0049 d7): `KeywordAll` keeps a row
/// holding every query term, `KeywordAny` one holding any, and `match: all`
/// narrows either to every term. The score is the count of distinct query
/// terms the row holds; PostgreSQL's is `ts_rank`, so the two stores agree
/// on the set and on the tie order, not on every rank. The tokenizer is a
/// stand-in for PostgreSQL's parser: it splits on every non-alphanumeric,
/// where the parser keeps a path, a version or a hyphenated word whole.
fn keyword_ranked<'a>(
    rows: impl Iterator<Item = &'a MemoryRecord>,
    kind: RetrieverKind,
    query: RetrievalQuery<'_>,
) -> Retrieved {
    let terms: Vec<String> = words(query.query).into_iter().collect();
    let require_all = kind == RetrieverKind::KeywordAll || query.match_mode == MatchMode::All;
    let mut candidates: Vec<Candidate> = rows
        .flat_map(units)
        .filter_map(|u| {
            let body = words(&u.text);
            let matched: Vec<String> = terms
                .iter()
                .filter(|t| body.contains(*t))
                .cloned()
                .collect();
            let keep = if require_all {
                !terms.is_empty() && matched.len() == terms.len()
            } else {
                !matched.is_empty()
            };
            #[allow(clippy::cast_precision_loss, reason = "a query has few terms")]
            let score = matched.len() as f32;
            keep.then_some(Candidate {
                memory_id: u.m.memory_id,
                kind: u.m.kind,
                ordinal: u.ordinal,
                body_bytes: u.bytes,
                score,
                matched,
                tokens: Vec::new(),
                more_passages: 0,
            })
        })
        .collect();
    hit_order(&mut candidates, |c| (c.score, c.memory_id));
    // `k` counts versions: a document keeps its best passage (ADR-0081 d4).
    let mut candidates = crate::search::one_unit_per_version(candidates);
    candidates.truncate(query.k);
    Retrieved {
        terms,
        candidates,
        ..Retrieved::default()
    }
}

/// One search unit as this store reads it (ADR-0081 d4): a document
/// version's passage, its search text and served bytes, or any other row
/// whole, its body, ordinal -1.
struct Unit<'a> {
    m: &'a MemoryRecord,
    ordinal: i32,
    text: std::borrow::Cow<'a, str>,
    bytes: u64,
}

/// `m`'s search units, cut by the one passage rule as the PostgreSQL store
/// cuts them at write.
fn units(m: &MemoryRecord) -> Vec<Unit<'_>> {
    let passages = m.passage_units();
    // A document with no passage is no unit, as in the PostgreSQL store.
    if passages.is_empty() && m.kind == MemoryKind::Document {
        return Vec::new();
    }
    if passages.is_empty() {
        return vec![Unit {
            m,
            ordinal: -1,
            text: searched_text(m),
            bytes: m.body_bytes,
        }];
    }
    passages
        .into_iter()
        .map(|p| Unit {
            m,
            ordinal: i32::try_from(p.passage.ordinal).unwrap_or(i32::MAX),
            text: std::borrow::Cow::Owned(p.search_text),
            bytes: p.body_bytes,
        })
        .collect()
}

/// Whether `m` counts in a reference set (ADR-0072 d4.2): a served tip of
/// the kinds, never a retirement, unexpired at `expired_at`.
/// This store's key for a form, its word: FNV-1a over the word's bytes, an
/// opaque key as PostgreSQL's token id is.
fn form_key(word: &str) -> i64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in word.bytes() {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    i64::from_ne_bytes(h.to_ne_bytes())
}

fn reference_row(m: &MemoryRecord, kinds: &[MemoryKind], expired_at: Option<i64>) -> bool {
    served_tip(m)
        && HIT_KINDS.contains(&m.kind)
        && !INSTRUCTION_HIT_KINDS.contains(&m.kind)
        && kinds.contains(&m.kind)
        && !expired_at.is_some_and(|now| m.valid.expired_at(now))
}

/// This store's words of `text` with repeats, in order: a row's length and
/// its term frequencies.
fn tokens(text: &str) -> Vec<String> {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_lowercase)
        .collect()
}

/// BM25, k1 1.2 and b 0.75 as the PostgreSQL statements write it, over
/// `rows` with the row count, mean length and document frequencies of
/// `reference` (ADR-0072 d7): a row's score is a function of the row, the
/// query and the reference set alone. Under `match: all` only rows holding
/// every word.
fn bm25_over_reference<'a>(
    rows: impl Iterator<Item = &'a MemoryRecord>,
    reference: &[&MemoryRecord],
    query: RetrievalQuery<'_>,
) -> Retrieved {
    let terms: Vec<String> = words(query.query).into_iter().collect();
    // N and each word's document frequency count versions, a document once
    // however many of its passages hold the word; the mean length is the
    // search units' (ADR-0081 d4; the review's reading R6 amended).
    let versions = reference.len() as u64;
    let words_of: Vec<BTreeSet<String>> = reference
        .iter()
        .map(|m| units(m).iter().flat_map(|u| words(&u.text)).collect())
        .collect();
    let reference: Vec<Unit<'_>> = reference.iter().copied().flat_map(units).collect();
    let n = versions;
    #[allow(clippy::cast_precision_loss, reason = "counts far below 2^52")]
    let avgdl = if reference.is_empty() {
        1.0
    } else {
        (reference
            .iter()
            .map(|u| tokens(&u.text).len())
            .sum::<usize>() as f64
            / reference.len() as f64)
            .max(1.0)
    };
    let df: Vec<u64> = terms
        .iter()
        .map(|t| words_of.iter().filter(|w| w.contains(t)).count() as u64)
        .collect();
    let mut candidates: Vec<Candidate> = rows
        .flat_map(units)
        .filter_map(|u| {
            let body = tokens(&u.text);
            #[allow(clippy::cast_precision_loss, reason = "a row has few words")]
            let dl = body.len() as f64;
            let mut matched = Vec::new();
            let mut score = 0.0_f64;
            for (t, d) in terms.iter().zip(&df) {
                let tf = body.iter().filter(|w| *w == t).count();
                // A word no reference row holds scores nothing, as on
                // PostgreSQL's postings and scan alike.
                if tf == 0 || *d == 0 {
                    continue;
                }
                matched.push(t.clone());
                #[allow(clippy::cast_precision_loss, reason = "a row has few words")]
                let tf = tf as f64;
                score += oml_domain::federation::idf(n, *d) * tf * 2.2
                    / (tf + 1.2 * (0.25 + 0.75 * dl / avgdl));
            }
            let keep = if query.match_mode == MatchMode::All {
                !terms.is_empty() && matched.len() == terms.len()
            } else {
                !matched.is_empty()
            };
            #[allow(
                clippy::cast_possible_truncation,
                reason = "a score as the statements serve it"
            )]
            let score = score as f32;
            keep.then_some(Candidate {
                memory_id: u.m.memory_id,
                kind: u.m.kind,
                ordinal: u.ordinal,
                body_bytes: u.bytes,
                score,
                matched,
                tokens: Vec::new(),
                more_passages: 0,
            })
        })
        .collect();
    hit_order(&mut candidates, |c| (c.score, c.memory_id));
    // `k` counts versions: a document keeps its best passage (ADR-0081 d4).
    let mut candidates = crate::search::one_unit_per_version(candidates);
    candidates.truncate(query.k);
    Retrieved {
        terms,
        candidates,
        ..Retrieved::default()
    }
}

// ---------------------------------------------------------------------------
// Journal store
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
struct QueueEntry {
    memory_id: Uuid,
    claimed_by: Option<Uuid>,
}

/// A workspace row migration 0006 left without a name: served to no one
/// until the lead's naming names it (postgres-schema.md names and tenants;
/// ADR-0026 d11).
#[derive(Debug, Clone)]
struct UnnamedWorkspace {
    parent_id: Option<Uuid>,
    /// The status the PoC stored: `protected` on the root, `development`
    /// on every other node, the only statuses its `workspace.create` wrote.
    status: WorkspaceStatus,
    crew: Option<Crew>,
}

#[derive(Debug, Default, Clone)]
struct TenantState {
    /// Every key this tenant issues folds at `tip`, unmarked, as migration
    /// 0081 left every key issued before it: a fixture for suites that test
    /// the reads of `tip` keys (ADR-0085 d7, "keys issued before this record
    /// keep tip").
    keys_at_tip: bool,
    /// Upload sessions, with whether their objects were recorded removed
    /// (ADR-0004 d3, as amended 2026-11-17).
    uploads: BTreeMap<Uuid, (crate::types::UploadSession, bool)>,
    /// Imports by id, the versions each recorded, each target's ledger by
    /// (target, source server, source tenant), and the rows' provenance
    /// (ADR-0084 d4, d8, d11).
    imports: BTreeMap<Uuid, crate::types::ImportRecord>,
    import_versions: Vec<(Uuid, crate::types::ImportedVersion)>,
    import_ledger: BTreeMap<(Uuid, String, String, String), crate::types::ImportLedgerEntry>,
    import_provenance: BTreeMap<Uuid, Value>,
    events: Vec<crate::domain::SignedEnvelope>,
    memories: BTreeMap<Uuid, MemoryRecord>,
    /// The findings list, in the order recorded (ADR-0074 d23), as
    /// `scan_findings` holds it.
    findings: Vec<(Uuid, crate::types::VersionFinding)>,
    /// Each workspace's memory ids, so a read names the rows of its nodes
    /// alone and its work never depends on another node's rows (ADR-0072
    /// d6's timing row).
    by_workspace: BTreeMap<Uuid, BTreeSet<Uuid>>,
    workspaces: BTreeMap<Uuid, WorkspaceRecord>,
    unnamed_workspaces: BTreeMap<Uuid, UnnamedWorkspace>,
    crews: BTreeMap<Uuid, CrewRecord>,
    /// Every key the tenant was issued, by id, revoked ones included, so
    /// their names stay held (ADR-0026 d10); a key `key.revoked` folded
    /// carries its `revoked_at` and resolves by hash no more.
    keys: BTreeMap<Uuid, KeyRecord>,
    /// A rotated key's previous hash and the end of its grace, by key id
    /// (postgres-schema.md `key_previous_hashes`; ADR-0096 d13).
    previous_hashes: BTreeMap<Uuid, (String, EventTime)>,
    /// Connect codes by id (postgres-schema.md `connect_codes`).
    connect_codes: BTreeMap<Uuid, ConnectCodeRecord>,
    /// Connections by id (postgres-schema.md `oauth_connections`).
    connections: BTreeMap<Uuid, ConnectionRecord>,
    /// The provider tenant's client rows by `client_id`
    /// (postgres-schema.md `oauth_clients`).
    oauth_clients: BTreeMap<String, OAuthClientRecord>,
    /// The provider tenant's authorization requests by their handle digest
    /// (postgres-schema.md `oauth_authorizations`).
    authorizations: BTreeMap<[u8; 32], AuthorizationRecord>,
    /// Token rows by their digest (postgres-schema.md `oauth_tokens`).
    tokens: BTreeMap<[u8; 32], TokenRecord>,
    /// Per key id, in commit order — which is epoch order.
    access: BTreeMap<Uuid, KeyAccess>,
    queue: Vec<QueueEntry>,
    /// Each status-ladder proposal with the seq of the event that proposed
    /// it, as `workspace_transitions.proposed_seq` holds it (ADR-0009 d3).
    transitions: BTreeMap<Uuid, (u64, TransitionRecord)>,
    /// Each release with its manifest, and each workspace's live admin
    /// re-point (migration 0080; ADR-0085 d1, d13).
    releases: BTreeMap<
        Uuid,
        (
            oml_domain::release::ReleaseRecord,
            Vec<oml_domain::release::ReleaseMember>,
        ),
    >,
    release_pointers: BTreeMap<Uuid, oml_domain::release::LatestPointer>,
    /// Each release's gate records, in the order recorded (migration 0083).
    release_gates: BTreeMap<Uuid, Vec<oml_domain::release::GateRecord>>,
    /// Test runs by id (migration 0082).
    test_runs: BTreeMap<Uuid, crate::types::TestRunRecord>,
    /// Each account's test runs by UTC day (`account_activity.test_runs`).
    test_run_meter: BTreeMap<(Uuid, String), u64>,
    /// Cached impact reports by release and read-scope digest (0084).
    impact_reports: BTreeMap<(Uuid, String), crate::types::ImpactRecord>,
    /// Gate-list proposals in the order proposed (0084).
    gate_lists: Vec<crate::types::GateListProposal>,
    outbox: Vec<OutboxRow>,
    idempotency: BTreeMap<(Uuid, Uuid, String), IdempotencyRecord>,
    /// The scopes an act claimed and has not settled or released, each with
    /// its request digest and claim id: the `idempotency` rows whose
    /// `committed_at` is null (ADR-0070 d5; #233).
    idempotency_claims: BTreeMap<(Uuid, Uuid, String), (String, Uuid)>,
    /// The web allowlist by the email's digest (postgres-schema.md
    /// `web_emails`; ADR-0045 d2).
    web_entries: BTreeMap<[u8; 32], WebEntry>,
    /// Web sessions by their token's digest (postgres-schema.md
    /// `web_sessions`; ADR-0045 d5).
    web_sessions: BTreeMap<[u8; 32], WebSessionRecord>,
    /// Capacity credentials by their digest: the session's token digest
    /// and the capacity (ADR-0070 d2).
    web_session_credentials: BTreeMap<[u8; 32], ([u8; 32], String)>,
    /// Claim edges by id.
    claim_edges: BTreeMap<Uuid, ClaimEdgeRecord>,
    /// Brief edges by id (ADR-0046 d7).
    brief_edges: BTreeMap<Uuid, BriefEdgeRecord>,
    /// The tenant's journalled default search pipeline (ADR-0049 d4).
    search_default: Option<String>,
    /// The tenant's federation policy and the nodes declining federated
    /// reads (ADR-0072 d5).
    federation: crate::federation::FederationPolicy,
    declining: BTreeSet<Uuid>,
    query_text_since: Option<EventTime>,
    /// One person's quota overrides by root (`user_quotas`; ADR-0068 d5).
    user_quotas: BTreeMap<Uuid, BTreeMap<oml_domain::signup::Quota, u64>>,
    /// Deletion requests by user: requested and, once closed, closed at
    /// (`web_deletion_requests`; ADR-0068 d6).
    deletion_requests: BTreeMap<Name, (EventTime, Option<EventTime>)>,
    /// Each account's writes and recalls by UTC day (`account_activity`;
    /// ADR-0071 d2).
    activity: BTreeMap<(Uuid, String), (u64, u64)>,
    /// Each account's exported bytes by UTC day (`account_activity.exports`;
    /// ADR-0084 d10).
    exports: BTreeMap<(Uuid, String), u64>,
    /// Every export's bytes by UTC day, the tenant's meter
    /// (`tenant_activity.exports`; ADR-0084 I19).
    tenant_exports: BTreeMap<String, u64>,
    /// The tenant's export policy and the admins' allowances by workspace,
    /// each with its end (`tenants.export_policy`, `export_allowances`;
    /// ADR-0084 d10).
    export_policy: oml_domain::export::ExportPolicy,
    export_allowances: BTreeMap<Uuid, crate::types::ExportAllowance>,
    /// The profile an admin assigned each account (`account_profiles`;
    /// ADR-0071 d5).
    account_profiles: BTreeMap<Uuid, String>,
    /// The end each version had before a ratified supersession replaced
    /// it, `None` for an open end, until a demotion restores it as the tip
    /// (`memories.valid_until_ratified` and `valid_until_before`, 0058;
    /// ADR-0089 d16, note of 2026-11-18).
    valid_until_before: BTreeMap<Uuid, Option<oml_domain::valid_time::ValidEnd>>,
    /// The admin investigations, by id (ADR-0089 d10; 0063).
    investigations: BTreeMap<Uuid, crate::types::Investigation>,
    /// Admin reads of each person's own root by month (ADR-0097 d16).
    admin_read_counts: BTreeMap<(Name, String), u64>,
    /// Notices by recipient, in the order written (ADR-0097 d20).
    notices: Vec<crate::types::NoticeRecord>,
    /// The authentication rows, by key and UTC day, with their counts
    /// (ADR-0097, answer 24).
    authentications: BTreeMap<(Uuid, String), u64>,
    /// The operator recoveries, in the order requested (ADR-0097 d19).
    recoveries: Vec<crate::types::RecoveryRecord>,
    /// The admin fixes, by id (ADR-0089 d3; 0064).
    fixes: BTreeMap<Uuid, crate::types::FixRecord>,
    /// The admin acts, by id (ADR-0097 d2; 0070).
    admin_acts: BTreeMap<Uuid, crate::types::AdminActRecord>,
    /// When each live admin entry's flag was accepted, by email digest
    /// (ADR-0097 d11; 0070 `web_emails.admin_since`).
    admin_since: BTreeMap<[u8; 32], EventTime>,
    /// Whether the tenant ever had two live admin persons: it is then no
    /// longer `sole_admin` (ADR-0097 d10; 0070 `tenants.sole_admin`).
    had_two_admins: bool,
}

/// BTreeMap journal-and-metadata store with a real lock per tenant: chain
/// assignment is serialized exactly as the Postgres adapter will serialize
/// it (ADR-0002 one chain head per tenant). A clone is another handle on the
/// same state, as a second `PgStore` handle is on the same database, so a
/// test can read through the port what the use-case it drives committed.
#[derive(Debug, Default, Clone)]
pub struct MemStore {
    /// When the authentication table was installed, deployment wide: the
    /// epoch until a test sets it (ADR-0097, answer 24).
    authentications_installed_at: Arc<Mutex<Option<EventTime>>>,
    /// The days the server ran, deployment wide (0090; answer 35 of
    /// 2026-12-03).
    heartbeat_days: Arc<Mutex<BTreeSet<String>>>,
    /// Every authentication row write fails as a lost connection would,
    /// until disarmed (ADR-0097, answer 26 reading 2).
    fail_authentication_writes: Arc<AtomicBool>,
    tenants: Arc<Mutex<BTreeMap<Uuid, Arc<Mutex<TenantState>>>>>,
    /// Whether every tenant reads `sole_admin` whatever its admin entries:
    /// see [`MemStore::keeping_sole_admin`].
    keep_sole_admin: Arc<AtomicBool>,
    /// The deployment's tenant namespace: each tenant's name, as `tenants`
    /// holds it (postgres-schema.md names and tenants). Locked after a
    /// tenant's own lock, never before it.
    tenant_names: Arc<Mutex<BTreeMap<Uuid, Name>>>,
    /// The event type whose next commit is refused, with the refusal, then
    /// forgotten.
    refuse_next: Arc<Mutex<Option<(&'static str, StoreError)>>>,
    /// The next idempotency lookup answers no record, then reads normally.
    miss_next_lookup: Arc<AtomicBool>,
    /// The next idempotency settle fails as a lost connection would, writing
    /// nothing, then settles normally: a failure between an act and its
    /// record (#233).
    fail_next_settle: Arc<AtomicBool>,
    /// Every `instruction_rows` read fails as a lost connection would,
    /// until disarmed: an outage of the skill and guardrail reads.
    fail_instruction_rows: Arc<AtomicBool>,
    /// The next `memory` read finds a held row promoted, as a verdict that
    /// lands between two reads of one request would leave it.
    promote_on_next_memory_read: Arc<AtomicBool>,
    /// The next commit parks once it has applied, until the park opens:
    /// an act whose commit landed and whose request is still in flight.
    park_after_commit: Arc<Mutex<Option<CommitPark>>>,
    /// Armed, the next commit makes the `workspace_children` read after it
    /// fail once: a step after an act's commit that fails.
    fail_children_after_commit: Arc<AtomicBool>,
    fail_next_children: Arc<AtomicBool>,
    /// The next commit panics once it has applied: a defect in an act
    /// after its commit landed.
    panic_after_commit: Arc<AtomicBool>,
    /// `similar_candidates` ignores its scope (a store that regressed), so
    /// a test proves the core admits by recall's rule on its own.
    widen_similar: Arc<AtomicBool>,
    /// How many names `resolve_name` has looked up, across every handle.
    name_lookups: Arc<AtomicU64>,
    /// How many ancestries `workspace_ancestry` has read, across every
    /// handle.
    ancestry_reads: Arc<AtomicU64>,
    /// The tenants whose partitions `create_tenant_partitions` created, in
    /// creation order: a held memory's row needs its tenant's partition, as
    /// the list-partitioned `memories` refuses a row no partition holds
    /// (postgres-schema.md, the per-tenant partitions; ADR-0034 d11).
    partitions: Arc<Mutex<Vec<Uuid>>>,
    /// The next partition creation's refusal, then forgotten.
    refuse_partition: Arc<Mutex<Option<StoreError>>>,
    /// What runs before the next chain-head read answers, then forgotten.
    before_head_read: Arc<Mutex<Option<Interleaved>>>,
    /// The commit landed just before the next head read, then forgotten.
    before_next_head: Arc<Mutex<Option<HeadInterleave>>>,
    /// Whether the `bm25` kind is answered with the any-word list, so the
    /// core's stages after the first (the reranker's, ADR-0053) can be
    /// tested over this store; never a law of `bm25`, which the in-memory
    /// store does not serve (ADR-0049 d7).
    bm25_as_any_word: bool,
    /// How many federation reads the store answered — the tenant's policy,
    /// the declining nodes and the reference counts — shared by every
    /// handle, so a law can hold that a recall made none (ADR-0072 d12).
    federation_reads: Arc<AtomicU64>,
    /// How many reads of an account's profile the store answered, shared
    /// by every handle, so a law can hold how often a request looks its
    /// account's limits up (ADR-0071 d3, d5).
    account_profile_reads: Arc<AtomicU64>,
    /// How many whole release manifests `release_members` read, shared by
    /// every handle, so a law can hold that a get by id reads one member
    /// (ADR-0085 d6; #550).
    manifest_reads: Arc<AtomicU64>,
    /// How many widen-signal reads the store answered: a held signal's
    /// query forms, read on a `scope` recall in place of any count
    /// (ADR-0072 d8, d12, as built by #244).
    widen_signal_reads: Arc<AtomicU64>,
    /// Whether the next vocabulary read yields once before it reads, so a
    /// test can commit while a widen signal's build is in flight (#244).
    pause_vocabulary: Arc<AtomicBool>,
    /// How many memory rows the recall path's reads visited, across every
    /// handle: a recall's work, counted, so a law can hold that it does not
    /// grow with rows the key cannot read (ADR-0072 d13 test 7; #278).
    rows_read: Arc<AtomicU64>,
    /// The keys `key` answers absent while a user root's listing still
    /// names them: a key gone between a use case's listing and its read.
    vanished_keys: Arc<Mutex<BTreeSet<Uuid>>>,
    /// Whether the next vocabulary read never returns, so a test can hold
    /// that the refresh stops a build at its timeout (#268).
    hang_vocabulary: Arc<AtomicBool>,
}

/// A future that is pending once, waking itself, then ready: a point where
/// a test's other future runs.
struct YieldOnce(bool);

impl Future for YieldOnce {
    type Output = ();
    fn poll(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<()> {
        if self.0 {
            std::task::Poll::Ready(())
        } else {
            self.0 = true;
            cx.waker().wake_by_ref();
            std::task::Poll::Pending
        }
    }
}

/// Work a test lands between a use case's reads and its commit: run once,
/// by [`MemStore::before_next_head_read`].
pub struct Interleaved(std::pin::Pin<Box<dyn Future<Output = ()> + Send>>);

impl std::fmt::Debug for Interleaved {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Interleaved")
    }
}

/// A commit built from the head it finds: the one a concurrent writer lands
/// between a use-case's earlier reads and its head read.
type HeadCommit = Box<dyn FnOnce(Option<&SignedEnvelope>) -> CommitRequest + Send>;

/// [`MemStore::commit_before_next_head`]'s armed commit.
struct HeadInterleave(HeadCommit);

impl std::fmt::Debug for HeadInterleave {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("HeadInterleave(..)")
    }
}

impl MemStore {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// `n` copies of the tenant's memory `memory_id` on its workspace, each a
    /// served tip of its own claim, inserted with no event: a large
    /// workspace for a timing law, built in one step (ADR-0072 d13 test 7).
    /// A held template's copies wait in the review queue, as a large queue
    /// for a count's bound. Answers the copies' ids.
    /// From now on every key `tenant_id` issues folds at `tip`, as a key
    /// issued before migration 0081 reads (ADR-0085 d7): a fixture for the
    /// suites written for `tip` keys before bindings.
    pub fn keep_keys_at_tip(&self, tenant_id: Uuid) {
        if let Some(tenant) = self.tenant_existing(tenant_id) {
            tenant.lock().expect("tenant lock").keys_at_tip = true;
        }
    }

    pub fn seed_copies(&self, tenant_id: Uuid, memory_id: Uuid, n: u32) -> Vec<Uuid> {
        let Some(tenant) = self.tenant_existing(tenant_id) else {
            return Vec::new();
        };
        let mut state = tenant.lock().expect("tenant lock");
        let Some(template) = state.memories.get(&memory_id).cloned() else {
            return Vec::new();
        };
        let mut ids = Vec::new();
        for i in 0..n {
            let mut copy = template.clone();
            copy.memory_id =
                Uuid::from_u128(0x5eed_0000_0000_0000_0000_0000_0000_0000 | u128::from(i));
            copy.claim_key = format!("{}-copy-{i}", template.claim_key);
            state
                .by_workspace
                .entry(copy.workspace_id)
                .or_default()
                .insert(copy.memory_id);
            if copy.status == MemoryStatus::Held {
                // A held copy waits in the review queue as a captured
                // version does.
                state.queue.push(QueueEntry {
                    memory_id: copy.memory_id,
                    claimed_by: None,
                });
            }
            ids.push(copy.memory_id);
            state.memories.insert(copy.memory_id, copy);
        }
        ids
    }

    /// How many memory rows the recall path's reads (`retrieve`, the
    /// reference and vocabulary counts, steering) visited on any handle.
    #[must_use]
    pub fn rows_read(&self) -> u64 {
        self.rows_read.load(Ordering::SeqCst)
    }

    /// The rows on `nodes`, read by workspace and counted in
    /// [`Self::rows_read`]: the one way the recall path's reads reach a
    /// memory row, so no read of it can skip the count (#278).
    fn rows_on<'s, 'n>(
        &self,
        state: &'s TenantState,
        nodes: impl Iterator<Item = &'n Uuid>,
    ) -> impl Iterator<Item = &'s MemoryRecord> {
        let rows_read = Arc::clone(&self.rows_read);
        nodes
            .filter_map(|n| state.by_workspace.get(n))
            .flatten()
            .filter_map(|id| state.memories.get(id))
            .inspect(move |_| {
                rows_read.fetch_add(1, Ordering::SeqCst);
            })
    }

    /// How many federation reads every handle of this store answered.
    #[must_use]
    pub fn federation_reads(&self) -> u64 {
        self.federation_reads.load(Ordering::SeqCst)
    }

    /// How many reads of an account's profile every handle of this store
    /// answered.
    #[must_use]
    pub fn account_profile_reads(&self) -> u64 {
        self.account_profile_reads.load(Ordering::SeqCst)
    }

    /// How many whole release manifests every handle of this store read.
    #[must_use]
    pub fn manifest_reads(&self) -> u64 {
        self.manifest_reads.load(Ordering::SeqCst)
    }

    /// Makes the next vocabulary read yield once before it reads (#244).
    pub fn pause_next_vocabulary_read(&self) {
        self.pause_vocabulary.store(true, Ordering::SeqCst);
    }

    /// Makes the next vocabulary read never return (#268).
    pub fn hang_next_vocabulary_read(&self) {
        self.hang_vocabulary.store(true, Ordering::SeqCst);
    }

    /// How many widen-signal reads every handle of this store answered.
    #[must_use]
    pub fn widen_signal_reads(&self) -> u64 {
        self.widen_signal_reads.load(Ordering::SeqCst)
    }

    /// The store that answers the `bm25` retriever with its any-word list:
    /// a first stage for the core's later stages to be tested over, never a
    /// ranking that claims to be BM25 (ADR-0053 d10).
    #[must_use]
    pub fn answering_bm25_with_any_word(self) -> Self {
        Self {
            bm25_as_any_word: true,
            ..self
        }
    }

    /// Every tenant of this store reads `sole_admin` (ADR-0097 d10)
    /// whatever its admin entries, so an admin key's widening acts take
    /// effect at once, marked: for suites about something else that add
    /// several admin entries. The admin act suite runs without it.
    #[must_use]
    pub fn keeping_sole_admin(self) -> Self {
        self.keep_sole_admin.store(true, Ordering::SeqCst);
        self
    }

    /// Refuses the next commit of an `event_type` event with
    /// `StoreError::Backend`, changing nothing, then commits normally again:
    /// a storage failure in the middle of a multi-commit use-case, on demand.
    #[must_use]
    pub fn refusing_next_commit_of(self, event_type: &'static str) -> Self {
        self.refuse_next_commit_of(
            event_type,
            StoreError::Backend(format!(
                "the double refused this {event_type} commit on request"
            )),
        );
        self
    }

    /// Refuses the next commit carrying an `event_type` event with `error`,
    /// writing none of its events, then commits normally again: a refusal a
    /// use-case cannot provoke through honest stores, such as a lost
    /// compare-and-set, armed on any handle mid-test.
    pub fn refuse_next_commit_of(&self, event_type: &'static str, error: StoreError) {
        *self.refuse_next.lock().expect("refusal lock") = Some((event_type, error));
    }

    /// Runs `work` before the next chain-head read answers, once: a use
    /// case reads the head just before it seals its commit, so `work`
    /// lands after the use case's other reads and before its commit, as a
    /// concurrent request's commit can. `work` may drive another use case
    /// on this store; its own head reads find nothing armed.
    pub fn before_next_head_read(&self, work: impl Future<Output = ()> + Send + 'static) {
        *self.before_head_read.lock().expect("interleave lock") = Some(Interleaved(Box::pin(work)));
    }

    /// Refuses the next `create_tenant_partitions` with `error`, creating
    /// nothing, then creates normally again: a lock timeout or a failed DDL,
    /// which the use-case cannot provoke through an honest store (ADR-0034
    /// d11).
    pub fn refuse_next_partition(&self, error: StoreError) {
        *self
            .refuse_partition
            .lock()
            .expect("partition refusal lock") = Some(error);
    }

    /// Test visibility: the tenants whose partitions were created, in
    /// creation order, a partition a failed genesis commit left included.
    #[must_use]
    pub fn partitions(&self) -> Vec<Uuid> {
        self.partitions.lock().expect("partitions lock").clone()
    }

    /// Test visibility: how many tenant rows the store holds, the rows a
    /// `tenant.genesis` or a naming gave a name.
    #[must_use]
    pub fn tenant_count(&self) -> usize {
        self.tenant_names.lock().expect("tenant names lock").len()
    }

    /// Test visibility: how many authorization-request rows the provider
    /// tenant holds (postgres-schema.md `oauth_authorizations`).
    #[must_use]
    pub fn authorization_count(&self) -> usize {
        self.tenant_existing(PROVIDER_TENANT).map_or(0, |provider| {
            provider.lock().expect("tenant lock").authorizations.len()
        })
    }

    /// Commits what `build` makes of the head it finds just before the next
    /// `chain_head` read, then reads that head normally: a concurrent
    /// writer's commit landing between a use-case's earlier reads and its
    /// head read, which a single-task test cannot otherwise interleave. A
    /// refusal of that commit is the head read's.
    pub fn commit_before_next_head(
        &self,
        build: impl FnOnce(Option<&SignedEnvelope>) -> CommitRequest + Send + 'static,
    ) {
        *self.before_next_head.lock().expect("interleave lock") =
            Some(HeadInterleave(Box::new(build)));
    }

    /// Answers the next idempotency lookup with no record, whatever is
    /// stored, then reads normally again: the lookup of an attempt that ran
    /// before a concurrent attempt under the same key committed, armed on
    /// any handle after that commit.
    pub fn miss_next_idempotency_lookup(&self) {
        self.miss_next_lookup.store(true, Ordering::SeqCst);
    }

    /// Fails the next idempotency settle with a backend error, writing
    /// nothing, then settles normally again: the act committed and its
    /// record was lost, as a process that dies between them loses it
    /// (#233).
    pub fn fail_next_idempotency_settle(&self) {
        self.fail_next_settle.store(true, Ordering::SeqCst);
    }

    /// Promotes the row the next `memory` read names, when it is held,
    /// before answering: a verdict that lands between two reads of one
    /// request.
    pub fn promote_on_next_memory_read(&self) {
        self.promote_on_next_memory_read
            .store(true, Ordering::SeqCst);
    }

    /// Fails every `instruction_rows` read with a backend error while
    /// `failing` is true: a store outage behind the skill and guardrail
    /// reads.
    pub fn fail_instruction_rows(&self, failing: bool) {
        self.fail_instruction_rows.store(failing, Ordering::SeqCst);
    }

    /// Parks the next commit once it has applied, until the returned park
    /// opens: the commit has landed and its caller has not seen it, which
    /// a test uses to drop the request at that point (#233).
    #[must_use]
    pub fn park_after_next_commit(&self) -> CommitPark {
        let park = CommitPark::default();
        *self.park_after_commit.lock().expect("park lock") = Some(park.clone());
        park
    }

    /// Fails the first `workspace_children` read after the next commit, as
    /// a lost connection would: a read an act makes after its commit fails
    /// (#233).
    pub fn fail_workspace_children_after_next_commit(&self) {
        self.fail_children_after_commit
            .store(true, Ordering::SeqCst);
    }

    /// Panics once the next commit has applied, as a defect after an act's
    /// commit would (#233).
    pub fn panic_after_next_commit(&self) {
        self.panic_after_commit.store(true, Ordering::SeqCst);
    }

    /// What runs after a commit applied, outside the tenant's lock.
    async fn after_commit(&self) {
        assert!(
            !self.panic_after_commit.swap(false, Ordering::SeqCst),
            "a defect after the commit applied"
        );
        if self
            .fail_children_after_commit
            .swap(false, Ordering::SeqCst)
        {
            self.fail_next_children.store(true, Ordering::SeqCst);
        }
        let park = self.park_after_commit.lock().expect("park lock").take();
        if let Some(park) = park {
            park.wait().await;
        }
    }

    /// Makes `similar_candidates` ignore its scope and name every version of
    /// the tenant that shares a key, as a store whose scope predicate
    /// regressed would: the core's own admission is then the only filter
    /// between the writer and a row it may not read (ADR-0050 d1).
    pub fn widen_similar_candidates(&self) {
        self.widen_similar.store(true, Ordering::SeqCst);
    }

    /// Sets a stored row's status, journalling nothing: a row in a state a
    /// test needs without the act that reaches it (the fix acts reach
    /// `demoted` and `erased`, ADR-0089 d16).
    /// A row the tenant does not hold is left absent.
    pub fn set_status(&self, tenant_id: Uuid, memory_id: Uuid, status: MemoryStatus) {
        if let Some(tenant) = self.tenant_existing(tenant_id)
            && let Some(memory) = tenant
                .lock()
                .expect("tenant lock")
                .memories
                .get_mut(&memory_id)
        {
            memory.status = status;
        }
    }

    /// Takes a stored row's approval away, journalling nothing: a promoted
    /// version as migration 0044's fill leaves one whose verdict it could
    /// not match, which no promotion through the port produces (ADR-0077
    /// d6). A row the tenant does not hold is left absent.
    pub fn forget_approval(&self, tenant_id: Uuid, memory_id: Uuid) {
        if let Some(tenant) = self.tenant_existing(tenant_id)
            && let Some(memory) = tenant
                .lock()
                .expect("tenant lock")
                .memories
                .get_mut(&memory_id)
        {
            memory.approval = None;
        }
    }

    /// Marks a stored row's approval `same_user`, journalling nothing: the
    /// approval a fix confirmed by the author's own person under
    /// development rules leaves (ADR-0089 d8), which takes an investigation
    /// and a fix to reach through the ports. A row the tenant does not hold,
    /// or one with no approval, is left as it is.
    pub fn mark_approval_same_user(&self, tenant_id: Uuid, memory_id: Uuid) {
        if let Some(tenant) = self.tenant_existing(tenant_id)
            && let Some(approval) = tenant
                .lock()
                .expect("tenant lock")
                .memories
                .get_mut(&memory_id)
                .and_then(|m| m.approval.as_mut())
        {
            approval.same_user = Some(true);
        }
    }

    /// Holds a pending transition proposal, journalling nothing: one a build
    /// before ADR-0085 d17 left inside a user root, which no proposal through
    /// the port now produces. The proposal's fold checks it as a journalled
    /// one would be checked.
    pub fn seed_pending_transition(&self, proposal: TransitionRecord) -> Result<(), StoreError> {
        let tenant = self.tenant(proposal.tenant_id);
        let mut state = tenant.lock().expect("tenant lock");
        let seq = state.transitions.len() as u64 + 1;
        propose_transition_fold(&mut state, seq, proposal)
    }

    fn tenant(&self, tenant_id: Uuid) -> Arc<Mutex<TenantState>> {
        Arc::clone(
            self.tenants
                .lock()
                .expect("tenants lock")
                .entry(tenant_id)
                .or_default(),
        )
    }

    /// Sets a held key's `used_by`, journalling nothing: a key a build
    /// before ADR-0097 d21 issued `used_by: service` with the admin role,
    /// which no issuance through the port now produces, so the first
    /// start's migration can be tested against it (D27 of 2026-11-28).
    pub fn seed_key_used_by(&self, tenant_id: Uuid, key_id: Uuid, used_by: oml_domain::UsedBy) {
        if let Some(key) = self
            .tenant(tenant_id)
            .lock()
            .expect("tenant lock")
            .keys
            .get_mut(&key_id)
        {
            key.used_by = used_by;
        }
    }

    /// Sets the tenant's export policy, as the deferred admin route will
    /// (ADR-0084 d10, reading I9).
    pub fn set_export_policy(&self, tenant_id: Uuid, policy: oml_domain::export::ExportPolicy) {
        self.tenant(tenant_id)
            .lock()
            .expect("tenant lock")
            .export_policy = policy;
    }

    /// Allows one workspace's export under `own_root` until `until`, or
    /// without an end, as the deferred allowance route will (ADR-0084 d10).
    pub fn allow_export(&self, tenant_id: Uuid, workspace_id: Uuid, until: Option<EventTime>) {
        self.tenant(tenant_id)
            .lock()
            .expect("tenant lock")
            .export_allowances
            .insert(
                workspace_id,
                crate::types::ExportAllowance {
                    workspace_id,
                    until,
                    set_by_key_id: Uuid::nil(),
                },
            );
    }

    fn tenant_existing(&self, tenant_id: Uuid) -> Option<Arc<Mutex<TenantState>>> {
        self.tenants
            .lock()
            .expect("tenants lock")
            .get(&tenant_id)
            .cloned()
    }

    /// The pre-tenant lookup: the first tenant whose state `find` matches,
    /// with the row. The tenants are listed before any tenant's lock is
    /// taken, since Connect takes the tenants' lock under a tenant's.
    fn find_in_tenants<T>(&self, find: impl Fn(&TenantState) -> Option<T>) -> Option<TenantRow<T>> {
        let tenants: Vec<(Uuid, Arc<Mutex<TenantState>>)> = self
            .tenants
            .lock()
            .expect("tenants lock")
            .iter()
            .map(|(id, state)| (*id, Arc::clone(state)))
            .collect();
        tenants.into_iter().find_map(|(tenant_id, state)| {
            find(&state.lock().expect("tenant lock")).map(|row| TenantRow { tenant_id, row })
        })
    }

    /// Test visibility: how many outbox rows a tenant has accumulated.
    #[must_use]
    pub fn outbox_len(&self, tenant_id: Uuid) -> usize {
        self.tenant_existing(tenant_id)
            .map_or(0, |t| t.lock().expect("tenant lock").outbox.len())
    }

    /// Points a key row at `user` as its user root, as no verb does: a
    /// fixture for the refusal of a key whose row names a node that is not a
    /// user root (ADR-0044 d14).
    pub fn set_key_user(&self, tenant_id: Uuid, key_id: Uuid, user: Option<Uuid>) {
        let tenant = self.tenant(tenant_id);
        let mut state = tenant.lock().expect("tenant lock");
        if let Some(key) = state.keys.get_mut(&key_id) {
            key.user = user;
        }
    }

    /// The tenant's authentication rows, by key and day, with their counts
    /// (ADR-0097, answer 24): a test's read of what no port lists.
    #[must_use]
    pub fn authentication_rows(&self, tenant_id: Uuid) -> Vec<(Uuid, String, u64)> {
        let tenant = self.tenant(tenant_id);
        let state = tenant.lock().expect("tenant lock");
        state
            .authentications
            .iter()
            .map(|((key, day), n)| (*key, day.clone(), *n))
            .collect()
    }

    /// Puts `entry` on its tenant's allowlist, as no verb of the store's
    /// does without a journalled act: a fixture for a name taken while a
    /// recovery waits (ADR-0097 d19).
    pub fn insert_web_entry(&self, entry: WebEntry) {
        let tenant = self.tenant(entry.tenant_id);
        let mut state = tenant.lock().expect("tenant lock");
        state.web_entries.insert(entry.email.digest().0, entry);
    }

    /// Arms or disarms the failure of every authentication row write: an
    /// outage of the table's write path (ADR-0097, answer 26 reading 2).
    pub fn fail_authentication_writes(&self, fail: bool) {
        self.fail_authentication_writes
            .store(fail, Ordering::SeqCst);
    }

    /// Sets when the authentication table was installed, as a migration's
    /// time is: coverage is bounded below by it (ADR-0097, answer 24).
    pub fn set_authentications_installed_at(&self, at: EventTime) {
        *self
            .authentications_installed_at
            .lock()
            .expect("installed lock") = Some(at);
    }

    /// Points a key row's `issued_by` at `issuer`, as no verb does: a
    /// fixture for doctor's flag of a server-issuer issuance outside the
    /// session-key shapes (ADR-0097 d18).
    pub fn set_key_issuer(&self, tenant_id: Uuid, key_id: Uuid, issuer: Uuid) {
        let tenant = self.tenant(tenant_id);
        let mut state = tenant.lock().expect("tenant lock");
        if let Some(key) = state.keys.get_mut(&key_id) {
            key.issued_by = Some(issuer);
        }
    }

    /// Sets a key row's `issuer_person`, as no verb does: a key a build
    /// before v0.8.6 issued, which recorded no issuer's person, for R4's
    /// reading (1) (ADR-0085 R4 of 2026-12-01).
    pub fn set_key_issuer_person(&self, tenant_id: Uuid, key_id: Uuid, person: Option<Name>) {
        let tenant = self.tenant(tenant_id);
        let mut state = tenant.lock().expect("tenant lock");
        if let Some(key) = state.keys.get_mut(&key_id) {
            key.issuer_person = person;
        }
    }

    /// Marks a key row revoked at `at`, as only the issuance's own cleanup
    /// does: a fixture for a linked key revoked after its link (ADR-0085
    /// d16).
    pub fn set_key_revoked(&self, tenant_id: Uuid, key_id: Uuid, at: EventTime) {
        let tenant = self.tenant(tenant_id);
        let mut state = tenant.lock().expect("tenant lock");
        if let Some(key) = state.keys.get_mut(&key_id) {
            key.revoked_at = Some(at);
        }
    }

    /// Makes `key` answer `key_id` absent from now on while
    /// `web_user_keys` still lists it: a key gone since a use case listed
    /// its user root's keys, which no verb does (ADR-0068 d8, #277).
    pub fn vanish_key(&self, key_id: Uuid) {
        self.vanished_keys
            .lock()
            .expect("vanished lock")
            .insert(key_id);
    }

    /// Test visibility: how many names have been looked up through
    /// `resolve_name` on any handle, so a test can show that a refusal came
    /// before any resolution (ADR-0026 d4).
    #[must_use]
    pub fn name_lookups(&self) -> u64 {
        self.name_lookups.load(Ordering::SeqCst)
    }

    /// How many ancestries `workspace_ancestry` has read on any handle, so a
    /// test can show a use case reads one per workspace, not one per row.
    #[must_use]
    pub fn ancestry_reads(&self) -> u64 {
        self.ancestry_reads.load(Ordering::SeqCst)
    }

    /// Holds `events` as one tenant's chain in the state migration 0006
    /// leaves a PoC store in: every event as it was signed, and a row with
    /// no name for each `tenant.genesis`, `workspace.create` and `key.issued`,
    /// with the crew objects, grants, denials and revocations the PoC folded
    /// (postgres-schema.md, "The migration that adds names"; ADR-0026 d11).
    /// A PoC `key.issued` never carried its value or its hash, so such a key
    /// authenticates nothing here. The chain must be the tenant's first.
    pub fn migrated_poc_chain(&self, events: Vec<SignedEnvelope>) -> Result<(), StoreError> {
        let Some(first) = events.first() else {
            return Err(StoreError::Backend(
                "an empty chain holds no row".to_owned(),
            ));
        };
        let tenant_id = first.envelope.tenant_id;
        let tenant = self.tenant(tenant_id);
        let mut state = tenant.lock().expect("tenant lock");
        if !state.events.is_empty() {
            return Err(StoreError::Backend(format!(
                "tenant {tenant_id} already holds a chain"
            )));
        }
        let mut staged = state.clone();
        for event in events {
            fold_poc_event(&mut staged, tenant_id, &event)?;
            staged.events.push(event);
        }
        *state = staged;
        // Migration 0009 gives every tenant it finds its partition
        // (ADR-0034 d11).
        self.partitions
            .lock()
            .expect("partitions lock")
            .push(tenant_id);
        Ok(())
    }
}

/// One payload field naming a row, as the PoC journalled it.
fn poc_id(payload: &Value, field: &str) -> Option<Uuid> {
    payload
        .get(field)
        .and_then(Value::as_str)
        .and_then(|id| Uuid::parse_str(id).ok())
}

fn poc_required_id(payload: &Value, field: &str) -> Result<Uuid, StoreError> {
    poc_id(payload, field).ok_or_else(|| {
        StoreError::Backend(format!(
            "a PoC event carries no {field} the double can fold"
        ))
    })
}

fn role_from_str(role: &str) -> Result<Role, StoreError> {
    [
        Role::Reader,
        Role::Contributor,
        Role::Submitter,
        Role::Reviewer,
        Role::Admin,
        Role::Operator,
    ]
    .into_iter()
    .find(|r| r.as_str() == role)
    .ok_or_else(|| StoreError::Backend(format!("{role:?} is not a key role")))
}

/// What the PoC folded from one event, every row it creates left without a
/// name, as 0006 leaves it.
fn fold_poc_event(
    state: &mut TenantState,
    tenant_id: Uuid,
    event: &SignedEnvelope,
) -> Result<(), StoreError> {
    // The PoC signed the former names; migrations 0006 and 0047 leave the
    // rows they made in the current names (ADR-0091 d4, d6).
    let env = &crate::app::read_as_current(&event.envelope)?;
    let payload = &env.payload;
    match env.event_type.as_str() {
        event_types::WORKSPACE_CREATE => {
            let crew = payload
                .get("crew")
                .filter(|c| !c.is_null())
                .map(|c| serde_json::from_value(c.clone()))
                .transpose()
                .map_err(|e| StoreError::Backend(e.to_string()))?;
            state.unnamed_workspaces.insert(
                poc_required_id(payload, "workspace_id")?,
                UnnamedWorkspace {
                    parent_id: poc_id(payload, "parent_id"),
                    status: if poc_id(payload, "parent_id").is_none() {
                        WorkspaceStatus::Protected
                    } else {
                        WorkspaceStatus::Development
                    },
                    crew,
                },
            );
        }
        event_types::KEY_ISSUED => {
            let key_id = poc_required_id(payload, "key_id")?;
            let role = role_from_str(payload.get("role").and_then(Value::as_str).unwrap_or(""))?;
            state.access.insert(
                key_id,
                KeyAccess {
                    issued_seq: env.seq,
                    grants: Vec::new(),
                    denials: Vec::new(),
                    lift_epochs: Vec::new(),
                    public_nodes: Vec::new(),
                },
            );
            state.keys.insert(
                key_id,
                KeyRecord {
                    profile: None,
                    key_id,
                    tenant_id,
                    role,
                    principal: payload
                        .get("principal")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_owned(),
                    used_by: UsedBy::Agent,
                    default_workspace: poc_id(payload, "default_workspace_id"),
                    issued_by: poc_id(payload, "issued_by_key_id"),
                    credential: Credential::Bearer,
                    key_hash: None,
                    name: None,
                    crew_id: None,
                    user: None,
                    revoked_at: None,
                    session_user: None,
                    // Migration 0014's column default: every key issued
                    // before guardrails holds the issuance default
                    // (proposed ADR-0037 d4).
                    guardrail_scope: oml_domain::guardrail::GuardrailScope::ISSUANCE_DEFAULT,
                    expiry: None,
                    requests_per_minute: None,
                    linked_user: None,
                    link_pending: None,
                    pending_act: None,
                    suspended: None,
                    issuer_person: None,
                    binding: oml_domain::binding::KeyBinding::default(),
                    linked_person_disabled: false,
                    issued_seq: 0,
                    relinked: None,
                    relink_window: None,
                },
            );
        }
        event_types::GRANT_ISSUED => {
            let key_id = poc_required_id(payload, "key_id")?;
            let grant = Grant {
                grant_id: poc_required_id(payload, "grant_id")?,
                node: poc_required_id(payload, "workspace_node_id")?,
                role: role_from_str(payload.get("role").and_then(Value::as_str).unwrap_or(""))?,
                deny: Vec::new(),
                covers: Covers::Subtree,
                create: false,
            };
            if let Some(access) = state.access.get_mut(&key_id) {
                access.grants.push(GrantRecord {
                    grant,
                    epoch: env.seq,
                });
            }
        }
        event_types::KEY_DENIED => {
            let key_id = poc_required_id(payload, "key_id")?;
            let denial = KeyDenial {
                denial_id: poc_required_id(payload, "denial_id")?,
                node: poc_required_id(payload, "workspace_node_id")?,
            };
            if let Some(access) = state.access.get_mut(&key_id) {
                access.denials.push(DenialRecord {
                    denial,
                    created_by: env.api_key_id.unwrap_or_default(),
                    epoch: env.seq,
                });
            }
        }
        event_types::KEY_REVOKED => {
            let key_id = poc_required_id(payload, "key_id")?;
            if let Some(key) = state.keys.get_mut(&key_id) {
                key.revoked_at = Some(env.at.clone());
            }
        }
        _ => {}
    }
    Ok(())
}

/// After a fold on the entry `hash`: its admin flag's acceptance, kept
/// while the entry stays an unpending admin entry of the same person and
/// started at `at` when it becomes one (`moved`, or no acceptance held), and
/// the sticky mark of a tenant that had two live admin persons, as 0070's
/// folds keep `web_emails.admin_since` and `tenants.sole_admin` (ADR-0097
/// d10, d11).
fn fold_admin_standing(state: &mut TenantState, hash: [u8; 32], at: &EventTime, moved: bool) {
    let live = state
        .web_entries
        .get(&hash)
        .is_some_and(|e| e.admin && !e.pending);
    if !live {
        state.admin_since.remove(&hash);
    } else if moved || !state.admin_since.contains_key(&hash) {
        state.admin_since.insert(hash, at.clone());
    }
    let persons: BTreeSet<&str> = state
        .web_entries
        .values()
        .filter(|e| e.admin && !e.pending && e.disabled_at.is_none())
        .map(|e| e.user.as_str())
        .collect();
    if persons.len() >= 2 {
        state.had_two_admins = true;
    }
}

/// The rows a grant or denial names must be held by its own tenant, as the
/// schema's tenant-scoped foreign keys require (postgres-schema.md `grants`,
/// `key_denials`).
fn require_held(state: &TenantState, key_id: Uuid, node: Uuid) -> Result<(), StoreError> {
    if !state.access.contains_key(&key_id) {
        return Err(StoreError::Backend(format!(
            "key {key_id} is not held by this tenant"
        )));
    }
    if !state.workspaces.contains_key(&node) {
        return Err(StoreError::Backend(format!(
            "workspace {node} is not held by this tenant"
        )));
    }
    Ok(())
}

/// A name its kind already holds in the namespace is refused, as the
/// unique indexes refuse it (postgres-schema.md names and tenants; ADR-0026
/// d5).
fn require_free_name<'a>(
    mut held: impl Iterator<Item = &'a Name>,
    kind: NamedKind,
    name: &Name,
) -> Result<(), StoreError> {
    if held.any(|h| h == name) {
        return Err(StoreError::NameTaken {
            kind,
            name: name.clone(),
        });
    }
    Ok(())
}

/// The root, and only the root, is named `universe`, as
/// `workspaces_universe_is_root` refuses otherwise: a non-root `universe` is
/// refused with `NameTaken`, as errors.md answers it, and a root of another
/// name as the backend's (postgres-schema.md `workspaces`; ADR-0026 d6).
/// The root is stored `protected` or refused as the backend's, as
/// `workspaces_universe_committed` refuses it (ADR-0009 d1).
fn require_universe_root(workspace: &WorkspaceRecord) -> Result<(), StoreError> {
    match (workspace.parent_id, workspace.name.as_str() == UNIVERSE) {
        (Some(_), true) => Err(StoreError::NameTaken {
            kind: NamedKind::Workspace,
            name: workspace.name.clone(),
        }),
        (None, false) => Err(StoreError::Backend(format!(
            "the root workspace {} is named universe, not {:?}",
            workspace.workspace_id,
            workspace.name.as_str()
        ))),
        // The root is permanently protected, as the schema's
        // workspaces_universe_committed CHECK holds (ADR-0009 d1).
        (None, true) if workspace.status != WorkspaceStatus::Protected => {
            Err(StoreError::Backend(format!(
                "the universe root {} is permanently protected, not {}",
                workspace.workspace_id,
                workspace.status.as_str()
            )))
        }
        _ => Ok(()),
    }
}

/// A workspace that has no name yet is served to no one, as the Postgres
/// store refuses it (postgres-schema.md names and tenants; ADR-0026 d11).
fn require_named(state: &TenantState, workspace_id: Uuid) -> Result<(), StoreError> {
    if state.unnamed_workspaces.contains_key(&workspace_id) {
        return Err(StoreError::Backend(format!(
            "workspace {workspace_id} has no name: the lead names every row that predates names \
             before it serves (ADR-0026 d11)"
        )));
    }
    Ok(())
}

/// A read that would list a child with no name yet fails closed, as
/// [`require_named`] does for the child itself.
fn require_no_unnamed_child(state: &TenantState, parents: &[Uuid]) -> Result<(), StoreError> {
    match state
        .unnamed_workspaces
        .iter()
        .find(|(_, w)| w.parent_id.is_some_and(|p| parents.contains(&p)))
    {
        Some((child, _)) => require_named(state, *child),
        None => Ok(()),
    }
}

/// A crew a row names must be its own tenant's, as the tenant-scoped
/// foreign keys onto `crews` require (postgres-schema.md `crews`).
fn require_crew(state: &TenantState, crew_id: Option<Uuid>) -> Result<(), StoreError> {
    match crew_id {
        Some(crew_id) if !state.crews.contains_key(&crew_id) => Err(StoreError::Backend(format!(
            "crew {crew_id} is not held by this tenant"
        ))),
        _ => Ok(()),
    }
}

/// A workspace's parent must be its own tenant's node, as the tenant-scoped
/// foreign key `(tenant_id, parent_id)` requires: another tenant's node is
/// refused as no node is (postgres-schema.md `workspaces`; ADR-0034 d12).
fn require_parent(state: &TenantState, parent_id: Option<Uuid>) -> Result<(), StoreError> {
    match parent_id {
        Some(parent_id) if !state.workspaces.contains_key(&parent_id) => Err(StoreError::Backend(
            format!("parent workspace {parent_id} is not held by this tenant"),
        )),
        _ => Ok(()),
    }
}

/// The one step forward from each rung, as `workspace_transitions_one_rung`
/// admits it (ADR-0009 d1).
fn one_rung(from: WorkspaceStatus, to: WorkspaceStatus) -> bool {
    matches!(
        (from, to),
        (WorkspaceStatus::Development, WorkspaceStatus::Protected)
            | (WorkspaceStatus::Protected, WorkspaceStatus::Frozen)
    )
}

/// `workspace.status_proposed`'s fold: what the store refuses, the double
/// refuses — a node or proposing key the tenant does not hold, a proposer
/// principal other than the one that key's row holds, a step other than
/// one rung forward, a record that is not pending, and an id already held
/// (0017_workarea_transitions.sql; ADR-0010 R2).
/// Whether only a person's verdict approves `m`: it, or the version it
/// replaces, is an instruction (ADR-0080 d16).
fn needs_person_row(memories: &BTreeMap<Uuid, MemoryRecord>, m: &MemoryRecord) -> bool {
    m.kind.class().needs_person()
        || m.replaces
            .and_then(|id| memories.get(&id))
            .is_some_and(|t| t.kind.class().needs_person())
}

/// `workspace_id` and its ancestors, nearest first; empty for a node the
/// tenant does not hold.
fn mem_ancestry(state: &TenantState, workspace_id: Uuid) -> Vec<Uuid> {
    let mut chain = Vec::new();
    let mut at = Some(workspace_id);
    while let Some(id) = at {
        let Some(node) = state.workspaces.get(&id) else {
            break;
        };
        if chain.contains(&id) {
            break;
        }
        chain.push(id);
        at = node.parent_id;
    }
    chain
}

/// The release `release_id` of the tenant in `wanted`, else the commit
/// writes nothing (migration 0080).
fn release_row(
    state: &TenantState,
    release_id: Uuid,
    wanted: oml_domain::release::ReleaseState,
) -> Result<
    &(
        oml_domain::release::ReleaseRecord,
        Vec<oml_domain::release::ReleaseMember>,
    ),
    StoreError,
> {
    let row = state
        .releases
        .get(&release_id)
        .ok_or_else(|| StoreError::Backend(format!("release {release_id} is not this tenant's")))?;
    if row.0.state != wanted {
        return Err(StoreError::Backend(format!(
            "release {release_id} is {}, not {}",
            row.0.state.as_str(),
            wanted.as_str()
        )));
    }
    Ok(row)
}

/// `workspace.release_proposed`'s fold (ADR-0085 d1, D3).
fn release_proposed_fold(
    state: &mut TenantState,
    seq: u64,
    at: &EventTime,
    (mut record, mut members, gates): (
        oml_domain::release::ReleaseRecord,
        Vec<oml_domain::release::ReleaseMember>,
        Vec<oml_domain::release::GateRecord>,
    ),
) -> Result<(), StoreError> {
    use oml_domain::release::ReleaseState;
    if !state.workspaces.contains_key(&record.workspace_id) {
        return Err(StoreError::Backend(format!(
            "workspace {} is not this tenant's",
            record.workspace_id
        )));
    }
    if state.releases.contains_key(&record.release_id) {
        return Err(StoreError::Backend(format!(
            "release {} is held already",
            record.release_id
        )));
    }
    if record.state != ReleaseState::Proposed || record.label.is_some() {
        return Err(StoreError::Backend(format!(
            "release {} is proposed with no label",
            record.release_id
        )));
    }
    if usize::try_from(record.member_count).ok() != Some(members.len()) {
        return Err(StoreError::Backend(format!(
            "release {}'s member count is not its manifest's",
            record.release_id
        )));
    }
    record.proposed_seq = seq;
    record.proposed_at = at.clone();
    state.release_gates.insert(record.release_id, gates);
    oml_domain::release::sort_members(&mut members);
    state.releases.insert(record.release_id, (record, members));
    Ok(())
}

/// Upserts `record` among a release's gate records: a gate is recorded
/// once, and a later record replaces it in place (ADR-0086 d6).
fn upsert_gate(state: &mut TenantState, release_id: Uuid, record: oml_domain::release::GateRecord) {
    let gates = state.release_gates.entry(release_id).or_default();
    match gates.iter_mut().find(|g| g.gate == record.gate) {
        Some(slot) => *slot = record,
        None => gates.push(record),
    }
}

fn propose_transition_fold(
    state: &mut TenantState,
    seq: u64,
    proposal: TransitionRecord,
) -> Result<(), StoreError> {
    require_held(state, proposal.proposer_key_id, proposal.workspace_id)?;
    if key_principal(state, proposal.proposer_key_id)? != proposal.proposer_principal {
        return Err(StoreError::Backend(format!(
            "transition {}'s proposer principal is not its proposing key's",
            proposal.transition_id
        )));
    }
    if !one_rung(proposal.from, proposal.to) {
        return Err(StoreError::Backend(format!(
            "a transition is one rung forward, never {} to {}",
            proposal.from.as_str(),
            proposal.to.as_str()
        )));
    }
    if proposal.state != TransitionState::Pending || proposal.ratifier_key_id.is_some() {
        return Err(StoreError::Backend(format!(
            "transition {} is proposed pending, with no ratifier",
            proposal.transition_id
        )));
    }
    if state.transitions.contains_key(&proposal.transition_id) {
        return Err(StoreError::Backend(format!(
            "transition {} is already held",
            proposal.transition_id
        )));
    }
    state
        .transitions
        .insert(proposal.transition_id, (seq, proposal));
    Ok(())
}

/// `workspace.status_transition`'s fold, as the ratifying transaction
/// applies it once the chain lock is held: a row that is not a proposal on
/// this node with this `to`, a ratifier key the tenant does not hold, and a
/// universe root moved off `protected` are defects; a row already ratified
/// or whose `from` is no longer the node's status is
/// [`StoreError::TransitionStale`]; a ratifier that is the proposing key or
/// holds the proposer's principal is [`StoreError::RatifierIsProposer`];
/// and a step to `frozen` with a direct child not `frozen` is
/// [`StoreError::ChildrenNotFrozen`]. Any refusal refuses the commit,
/// which writes nothing (ADR-0009 d1, d3, d4; ADR-0010 R2; workspaces.md,
/// ratification re-checks).
fn ratify_transition_fold(
    state: &mut TenantState,
    transition_id: Uuid,
    workspace_id: Uuid,
    to: WorkspaceStatus,
    ratifier_key_id: Uuid,
) -> Result<(), StoreError> {
    let defect = || {
        StoreError::Backend(format!(
            "transition {transition_id} is not a proposal on workspace {workspace_id} to {}",
            to.as_str()
        ))
    };
    let Some((_, row)) = state.transitions.get(&transition_id) else {
        return Err(defect());
    };
    let Some(node) = state.workspaces.get(&workspace_id) else {
        return Err(defect());
    };
    if row.workspace_id != workspace_id || row.to != to {
        return Err(defect());
    }
    if row.state != TransitionState::Pending || node.status != row.from {
        return Err(StoreError::TransitionStale {
            transition_id,
            workspace_id,
            from: row.from,
            to: row.to,
        });
    }
    require_held(state, ratifier_key_id, workspace_id)?;
    let ratifier_principal = key_principal(state, ratifier_key_id)?;
    if ratifier_is_proposer(
        row.proposer_key_id,
        &row.proposer_principal,
        ratifier_key_id,
        ratifier_principal,
    ) {
        return Err(StoreError::RatifierIsProposer { transition_id });
    }
    if to == WorkspaceStatus::Frozen && child_not_frozen(state, workspace_id) {
        return Err(StoreError::ChildrenNotFrozen {
            transition_id,
            workspace_id,
        });
    }
    if node.parent_id.is_none() && to != WorkspaceStatus::Protected {
        return Err(StoreError::Backend(
            "the universe root is permanently protected".to_owned(),
        ));
    }
    if let Some(node) = state.workspaces.get_mut(&workspace_id) {
        node.status = to;
    }
    if let Some((_, row)) = state.transitions.get_mut(&transition_id) {
        row.state = TransitionState::Ratified;
        row.ratifier_key_id = Some(ratifier_key_id);
    }
    Ok(())
}

/// The principal the tenant's key row `key_id` holds, revoked or not.
fn key_principal(state: &TenantState, key_id: Uuid) -> Result<&str, StoreError> {
    state
        .keys
        .get(&key_id)
        .map(|k| k.principal.as_str())
        .ok_or_else(|| StoreError::Backend(format!("key {key_id} is not held by this tenant")))
}

/// Whether any direct child of `workspace_id`, named or not, stands on a
/// rung other than `frozen` (ADR-0009 d4).
fn child_not_frozen(state: &TenantState, workspace_id: Uuid) -> bool {
    state
        .workspaces
        .values()
        .filter(|w| w.parent_id == Some(workspace_id))
        .map(|w| w.status)
        .chain(
            state
                .unnamed_workspaces
                .values()
                .filter(|w| w.parent_id == Some(workspace_id))
                .map(|w| w.status),
        )
        .any(|status| status != WorkspaceStatus::Frozen)
}

/// Names the tenant at its genesis, as the `tenants` row does: a tenant
/// that has its row keeps it, name included, and a name another tenant
/// holds is refused (postgres-schema.md names and tenants; ADR-0026 d1).
fn name_tenant(
    names: &mut BTreeMap<Uuid, Name>,
    tenant_id: Uuid,
    name: &Name,
) -> Result<(), StoreError> {
    if names.contains_key(&tenant_id) {
        return Ok(());
    }
    require_free_name(names.values(), NamedKind::Tenant, name)?;
    names.insert(tenant_id, name.clone());
    Ok(())
}

/// Names a tenant that predates names, as the naming's fold of its row
/// does: one that already has its name is refused, and so is a name another
/// tenant holds (ADR-0026 d11).
fn assign_tenant_name(
    names: &mut BTreeMap<Uuid, Name>,
    tenant_id: Uuid,
    name: &Name,
) -> Result<(), StoreError> {
    if names.contains_key(&tenant_id) {
        return Err(StoreError::Backend(format!(
            "tenant {tenant_id} is not a row without a name"
        )));
    }
    require_free_name(names.values(), NamedKind::Tenant, name)?;
    names.insert(tenant_id, name.clone());
    Ok(())
}

/// A second live version of `memory`'s ordinal under its `claim_key` in its
/// workspace is refused, as `memories_claim_version` refuses it.
fn require_free_ordinal(state: &TenantState, memory: &MemoryRecord) -> Result<(), StoreError> {
    if state.memories.values().any(|m| {
        m.workspace_id == memory.workspace_id
            && m.claim_key == memory.claim_key
            && m.version == memory.version
            && LIVE.contains(&m.status)
    }) {
        return Err(StoreError::Backend(format!(
            "version {} of claim_key {:?} is already live in this workspace",
            memory.version, memory.claim_key
        )));
    }
    Ok(())
}

/// Voids, in the commit of `seq`, every code of `key_id` from which no
/// connection has opened, spent or not, and not voided already
/// (roles-and-keys.md connect codes; ADR-0031 d8).
fn void_unopened_codes(state: &mut TenantState, key_id: Uuid, seq: u64) {
    let opened: BTreeSet<Uuid> = state
        .connections
        .values()
        .filter(|c| c.key_id == key_id && c.opened_seq.is_some())
        .map(|c| c.code_id)
        .collect();
    for code in state
        .connect_codes
        .values_mut()
        .filter(|c| c.key_id == key_id && c.voided_seq.is_none() && !opened.contains(&c.code_id))
    {
        code.voided_seq = Some(seq);
    }
}

/// Refuses a pair either of whose digests a token row holds already, as
/// the `oauth_tokens` primary key does (ADR-0031 d10).
fn require_free_tokens(state: &TenantState, tokens: &TokenPair) -> Result<(), StoreError> {
    if tokens.access.token_hash == tokens.refresh.token_hash
        || state.tokens.contains_key(&tokens.access.token_hash.0)
        || state.tokens.contains_key(&tokens.refresh.token_hash.0)
    {
        return Err(StoreError::Backend(
            "a token digest is held already".to_owned(),
        ));
    }
    Ok(())
}

/// Inserts a checked pair's two rows of `connection_id`, created at `at`.
fn insert_tokens(state: &mut TenantState, connection_id: Uuid, tokens: TokenPair, at: &EventTime) {
    for (minted, kind) in [
        (tokens.access, TokenKind::Access),
        (tokens.refresh, TokenKind::Refresh),
    ] {
        state.tokens.insert(
            minted.token_hash.0,
            TokenRecord {
                token_hash: minted.token_hash,
                connection_id,
                kind,
                expires_at: minted.expires_at,
                rotated_at: None,
                created_at: at.clone(),
            },
        );
    }
}

/// Whether `expires_at` has passed at `at`: a row lives while its expiry is
/// later than the instant, as the store's `expires_at > $at` reads it.
fn lapsed(expires_at: &EventTime, at: &EventTime) -> bool {
    expires_at.unix_micros() <= at.unix_micros()
}

/// Applies one fold, or refuses it before changing anything — what the
/// schema refuses, the double refuses, so the commit stays all or nothing.
/// `seq` and `at` are the commit's event seq and time: a key's
/// `issued_seq` and `revoked_at`, a grant's or denial's epoch and a
/// memory's `promoted_at`.
fn apply_fold(
    state: &mut TenantState,
    tenant_id: Uuid,
    fold: MetadataFold,
    seq: u64,
    at: &EventTime,
) -> Result<(), StoreError> {
    match fold {
        // The tenant's name is the deployment's, applied by the commit.
        MetadataFold::TenantGenesis { .. }
        | MetadataFold::VerdictRecorded { .. }
        | MetadataFold::AdminRead
        | MetadataFold::SigningKeyRotated => {}
        MetadataFold::AdminMemoryRead {
            investigation_id,
            key_id,
            persons,
        } => {
            match state
                .investigations
                .get_mut(&investigation_id)
                .filter(|i| i.key_id == key_id && i.closed_at.is_none())
            {
                Some(i) => i.reads += 1,
                None => return Err(StoreError::InvestigationNotOpen { investigation_id }),
            }
            let month = at.as_str().get(..7).unwrap_or_default().to_owned();
            for person in persons {
                *state
                    .admin_read_counts
                    .entry((person, month.clone()))
                    .or_default() += 1;
            }
        }
        MetadataFold::NoticeWritten {
            notice_id,
            kind,
            act_id,
            recipients,
            detail,
        } => {
            for recipient in recipients {
                state.notices.push(crate::types::NoticeRecord {
                    notice_id,
                    recipient,
                    kind,
                    act_id,
                    detail: detail.clone(),
                    at: at.clone(),
                    dismissed_at: None,
                });
            }
        }
        MetadataFold::NoticeDismissed {
            notice_id,
            recipient,
        } => {
            match state.notices.iter_mut().find(|n| {
                n.notice_id == notice_id && n.recipient == recipient && n.dismissed_at.is_none()
            }) {
                Some(n) => n.dismissed_at = Some(at.clone()),
                None => {
                    return Err(StoreError::Backend(format!(
                        "notice {notice_id} is not an undismissed notice of {}",
                        recipient.as_str()
                    )));
                }
            }
        }
        MetadataFold::NoticeKeyKept { notice_id, key_id } => {
            let mut kept = 0;
            for n in state.notices.iter_mut().filter(|n| {
                n.notice_id == notice_id && n.kind == oml_domain::notice::NoticeKind::RelinkedKeys
            }) {
                let list = n
                    .detail
                    .as_object_mut()
                    .map(|o| o.entry("kept").or_insert_with(|| serde_json::json!([])));
                if let Some(serde_json::Value::Array(list)) = list {
                    list.push(serde_json::json!(key_id.to_string()));
                }
                kept += 1;
            }
            if kept == 0 {
                return Err(StoreError::Backend(format!(
                    "notice {notice_id} is no relinked_keys notice of this tenant"
                )));
            }
        }
        MetadataFold::ImportErasureNoticeKept { notice_id } => {
            let mut kept = 0;
            for n in state.notices.iter_mut().filter(|n| {
                n.notice_id == notice_id
                    && n.kind == oml_domain::notice::NoticeKind::ImportErasure
                    && n.dismissed_at.is_none()
            }) {
                n.dismissed_at = Some(at.clone());
                kept += 1;
            }
            if kept == 0 {
                return Err(StoreError::NoticeNotOpen { notice_id });
            }
        }
        MetadataFold::RecoveryRequested(recovery) => {
            if state
                .recoveries
                .iter()
                .any(|r| r.state == crate::types::RecoveryState::Requested)
            {
                return Err(StoreError::Backend(
                    "the tenant already holds a requested recovery".to_owned(),
                ));
            }
            let mut recovery = recovery;
            recovery.requested_at = at.clone();
            state.recoveries.push(recovery);
        }
        MetadataFold::RecoverySettled {
            recovery_id,
            state: to,
        } => match state.recoveries.iter_mut().find(|r| {
            r.recovery_id == recovery_id && r.state == crate::types::RecoveryState::Requested
        }) {
            Some(r) => {
                r.state = to;
                r.settled_at = Some(at.clone());
            }
            None => {
                return Err(StoreError::Backend(format!(
                    "recovery {recovery_id} is not a requested recovery"
                )));
            }
        },
        MetadataFold::AdminActEffectKept { act_id, effect } => {
            match state.admin_acts.get_mut(&act_id) {
                Some(held)
                    if held.state == oml_domain::admin_act::AdminActState::PendingConfirmation =>
                {
                    held.effect = effect;
                }
                _ => {
                    return Err(StoreError::Backend(format!(
                        "admin act {act_id} is not pending"
                    )));
                }
            }
        }
        MetadataFold::AdminAct(act) => {
            use oml_domain::admin_act::AdminActState as St;
            match state.admin_acts.get_mut(&act.act_id) {
                None => {
                    if !matches!(act.state, St::Effective | St::PendingConfirmation) {
                        return Err(StoreError::Backend(format!(
                            "admin act {} starts {}, not effective or pending",
                            act.act_id,
                            act.state.as_str()
                        )));
                    }
                    state.admin_acts.insert(act.act_id, *act);
                }
                Some(held) => {
                    let admitted = match act.state {
                        // A time box took effect at once and is settled
                        // afterwards (ADR-0097 d13).
                        St::Confirmed => {
                            held.state == St::PendingConfirmation
                                || (held.state == St::Effective && held.timebox())
                        }
                        St::Expired => held.state == St::PendingConfirmation,
                        St::Declined => {
                            held.state == St::PendingConfirmation
                                || (held.state == St::Effective
                                    && (held.sole_admin || held.timebox()))
                        }
                        St::Contested => held.state == St::Effective,
                        St::Settled => matches!(held.state, St::Effective | St::Contested),
                        St::Effective | St::PendingConfirmation => false,
                    };
                    if !admitted {
                        return Err(StoreError::Backend(format!(
                            "admin act {} moves from {} to {}",
                            act.act_id,
                            held.state.as_str(),
                            act.state.as_str()
                        )));
                    }
                    held.state = act.state;
                    held.confirmed_by_person = act.confirmed_by_person;
                    held.settled_by_key_id = act.settled_by_key_id;
                    held.confirm_reason = act.confirm_reason;
                    held.settled_at = Some(at.clone());
                    // A settlement's outcome joins the stored effect, as
                    // the Postgres fold merges it (data-8).
                    if act.state == St::Settled
                        && let Some(outcome) = act.effect.get("outcome")
                    {
                        if !held.effect.is_object() {
                            held.effect = serde_json::json!({});
                        }
                        held.effect["outcome"] = outcome.clone();
                    }
                    if act.state == St::Confirmed {
                        let act_id = act.act_id;
                        for key in state
                            .keys
                            .values_mut()
                            .filter(|k| k.pending_act == Some(act_id))
                        {
                            key.pending_act = None;
                        }
                    }
                }
            }
        }
        MetadataFold::AdminFixRecorded(fix) => {
            // The served version reads `act: admin_fix`, unconfirmed, used
            // by a person, never naming which admin (ADR-0089 d7).
            // The mark names a version the store holds, else nothing
            // commits (ADR-0089 d7), as the store's one-row update.
            // An unconfirmed fix whose mark this one takes over is settled
            // `superseded` by it, as the store's update before the mark
            // (ADR-0089 d17, the reading of 2026-11-19).
            let earlier = fix
                .served_id
                .and_then(|id| state.memories.get(&id))
                .and_then(|m| m.approval.as_ref())
                .and_then(|a| a.fix)
                .map(|mark| mark.fix_id)
                .filter(|id| *id != fix.fix_id);
            if let Some(earlier) = earlier
                && let Some(f) = state
                    .fixes
                    .get_mut(&earlier)
                    .filter(|f| f.state == crate::types::FixState::Unconfirmed)
            {
                f.state = crate::types::FixState::Superseded;
                f.superseded_by = Some(fix.fix_id);
                f.settled_at = Some(at.clone());
            }
            let served = match fix.served_id {
                Some(id) => Some(
                    state
                        .memories
                        .get_mut(&id)
                        .ok_or(StoreError::FixVersionMissing { fix_id: fix.fix_id })?,
                ),
                None => None,
            };
            if let Some(memory) = served {
                let at = memory
                    .approval
                    .as_ref()
                    .map_or_else(|| fix.fixed_at.clone(), |a| a.at.clone());
                memory.approval = Some(Box::new(crate::types::Approval {
                    used_by: oml_domain::UsedBy::Person,
                    same_user: Some(false),
                    person: Some(true),
                    at,
                    fix: Some(crate::types::FixMark {
                        fix_id: fix.fix_id,
                        confirmed: false,
                        reverted: false,
                        written: matches!(
                            fix.act,
                            crate::types::FixAct::Edit | crate::types::FixAct::Retire
                        ),
                    }),
                }));
            }
            // An import rollback's held members read `rolled_back` in
            // their provenance (ADR-0089 d2; lane E's reading).
            for member in fix.members.iter().filter(|m| m.outcome == "marked") {
                let provenance = state
                    .import_provenance
                    .entry(member.memory_id)
                    .or_insert_with(|| serde_json::json!({}));
                provenance["rolled_back"] = Value::Bool(true);
            }
            state.fixes.insert(fix.fix_id, *fix);
        }
        MetadataFold::AdminFixSettled {
            fix_id,
            state: settled,
            settled_by_key_id,
            same_user,
            restored_id,
            served_id,
        } => {
            let Some(fix) = state
                .fixes
                .get_mut(&fix_id)
                .filter(|f| f.state == crate::types::FixState::Unconfirmed)
            else {
                return Err(StoreError::FixSettled { fix_id });
            };
            fix.state = settled;
            fix.settled_by_key_id = Some(settled_by_key_id);
            fix.settled_same_user = Some(same_user);
            fix.settled_at = Some(at.clone());
            fix.restored_id = restored_id;
            let marked: Vec<Uuid> = fix
                .members
                .iter()
                .filter(|m| m.outcome == "marked")
                .map(|m| m.memory_id)
                .collect();
            // An import rollback settles its members with it, as the
            // store's update does (ADR-0089 d2, d8; lane E's reading).
            let confirmed = settled == crate::types::FixState::Confirmed;
            let mut served_members = Vec::new();
            for member in state.fixes.values_mut().filter(|f| {
                f.parent_id == Some(fix_id) && f.state == crate::types::FixState::Unconfirmed
            }) {
                member.settled_at = Some(at.clone());
                if confirmed {
                    member.state = crate::types::FixState::Confirmed;
                    member.settled_by_key_id = Some(settled_by_key_id);
                    member.settled_same_user = Some(same_user);
                    served_members.extend(member.served_id.map(|id| (id, member.fix_id)));
                } else {
                    member.state = crate::types::FixState::Superseded;
                    member.superseded_by = Some(fix_id);
                }
            }
            for (served, member_id) in served_members {
                if let Some(approval) = state
                    .memories
                    .get_mut(&served)
                    .and_then(|m| m.approval.as_mut())
                    && let Some(mut mark) = approval.fix.filter(|f| f.fix_id == member_id)
                {
                    mark.confirmed = true;
                    approval.same_user = Some(same_user);
                    approval.fix = Some(mark);
                }
            }
            if !confirmed {
                for id in marked {
                    if let Some(Value::Object(provenance)) = state.import_provenance.get_mut(&id) {
                        provenance.remove("rolled_back");
                    }
                }
            }
            // The served version, by its id: confirmed and `same_user` as
            // judged, or marked reverted (ADR-0089 d7, d17).
            if let Some(served) = served_id {
                let Some((approval, mark)) = state
                    .memories
                    .get_mut(&served)
                    .and_then(|m| m.approval.as_mut())
                    .and_then(|a| {
                        let mark = a.fix.filter(|f| f.fix_id == fix_id)?;
                        Some((a, mark))
                    })
                else {
                    return Err(StoreError::FixVersionMissing { fix_id });
                };
                let mut mark = mark;
                if settled == crate::types::FixState::Confirmed {
                    mark.confirmed = true;
                    approval.same_user = Some(same_user);
                } else {
                    mark.reverted = true;
                }
                approval.fix = Some(mark);
            }
        }
        MetadataFold::InvestigationOpened {
            investigation_id,
            key_id,
            reason,
        } => {
            state.investigations.insert(
                investigation_id,
                crate::types::Investigation {
                    investigation_id,
                    key_id,
                    reason,
                    opened_at: at.clone(),
                    reads: 0,
                    closed_at: None,
                },
            );
        }
        MetadataFold::InvestigationClosed {
            investigation_id,
            key_id,
        } => {
            match state
                .investigations
                .get_mut(&investigation_id)
                .filter(|i| i.key_id == key_id && i.closed_at.is_none())
            {
                Some(i) => i.closed_at = Some(at.clone()),
                None => return Err(StoreError::InvestigationNotOpen { investigation_id }),
            }
        }
        MetadataFold::WorkspaceImported(ended) => {
            let Some(import) = state.imports.get_mut(&ended.import_id) else {
                return Err(StoreError::Backend(format!(
                    "import {} is not held",
                    ended.import_id
                )));
            };
            if import.state != oml_domain::import::ImportState::Running {
                return Err(StoreError::Backend(format!(
                    "import {} is not running",
                    ended.import_id
                )));
            }
            import.state = oml_domain::import::ImportState::Done;
            import.ended_at = Some(at.clone());
            import.counts = ended.counts;
            import.refusals = ended.refusals;
            // I12: the pin its begin wrote never moves; the export instant
            // only advances.
            let entry = state
                .import_ledger
                .entry((
                    ended.target_workspace_id,
                    ended.source_server_id,
                    ended.source_tenant_id,
                    ended.source_workspace,
                ))
                .or_insert_with(|| ended.ledger.clone());
            if ended.ledger.exported_at > entry.exported_at {
                entry.exported_at = ended.ledger.exported_at;
            }
            entry.release_label = ended.ledger.release_label;
            entry.release_manifest_digest = ended.ledger.release_manifest_digest;
        }
        MetadataFold::WorkspaceExported { user_root, bytes } => {
            let day = oml_domain::usage::day_of(at).to_owned();
            *state.tenant_exports.entry(day.clone()).or_default() += bytes;
            if let Some(root) = user_root {
                *state.exports.entry((root, day)).or_default() += bytes;
            }
        }
        MetadataFold::SearchDefaultSet { pipeline } => state.search_default = pipeline,
        MetadataFold::FederationPolicySet(policy) => state.federation = policy,
        MetadataFold::ExportPolicySet(policy) => state.export_policy = policy,
        MetadataFold::ExportAllowanceSet(allowance) => {
            state
                .export_allowances
                .insert(allowance.workspace_id, allowance);
        }
        MetadataFold::WorkspaceFederationSet {
            workspace_id,
            accept_federated,
        } => {
            if !state.workspaces.contains_key(&workspace_id) {
                return Err(StoreError::Backend(format!(
                    "workspace {workspace_id} is not held by this tenant"
                )));
            }
            if accept_federated {
                state.declining.remove(&workspace_id);
            } else {
                state.declining.insert(workspace_id);
            }
        }
        MetadataFold::WorkspacePublicSet {
            workspace_id,
            public,
            act_id,
        } => {
            let Some(node) = state.workspaces.get_mut(&workspace_id) else {
                return Err(StoreError::Backend(format!(
                    "workspace {workspace_id} is not held by this tenant"
                )));
            };
            node.public = public;
            node.public_act_id = Some(act_id);
        }
        MetadataFold::TelemetrySettingsSet { query_text_since } => {
            state.query_text_since = query_text_since;
        }
        MetadataFold::WorkspaceCreated(workspace) => {
            require_universe_root(&workspace)?;
            // Unique in its namespace: the shared one, or its user root's,
            // as the two unique indexes hold (ADR-0044 d5).
            require_free_name(
                state
                    .workspaces
                    .values()
                    .filter(|w| w.namespace == workspace.namespace)
                    .map(|w| &w.name),
                NamedKind::Workspace,
                &workspace.name,
            )?;
            if let Some(root) = workspace.namespace
                && !state.workspaces.get(&root).is_some_and(|w| w.user_root)
            {
                return Err(StoreError::Backend(format!(
                    "workspace {}'s namespace {root} is not a user root of this tenant",
                    workspace.workspace_id
                )));
            }
            require_crew(state, workspace.crew_id)?;
            require_parent(state, workspace.parent_id)?;
            state.workspaces.insert(workspace.workspace_id, workspace);
        }
        MetadataFold::WebEmailAllowed(entry) => {
            let hash = entry.email.digest().0;
            if state.web_entries.contains_key(&hash) {
                return Err(StoreError::EmailTaken);
            }
            state.web_entries.insert(hash, entry);
            fold_admin_standing(state, hash, at, false);
        }
        MetadataFold::WebEntryRestored {
            fold,
            email_hash,
            admin_since,
        } => {
            apply_fold(state, tenant_id, *fold, seq, at)?;
            // The restored flag keeps the acceptance the act took away
            // (ADR-0097 d8, d11; #536).
            if state.admin_since.contains_key(&email_hash.0) {
                state.admin_since.insert(email_hash.0, admin_since);
            }
        }
        MetadataFold::WebEmailChanged {
            entry,
            keep_an_admin,
        } => {
            let hash = entry.email.digest();
            // A change that leaves the entry pending un-flags it as an
            // un-flagging does: a pending entry signs in to nothing
            // (ADR-0045 d10; d2's note of 2026-11-19).
            if keep_an_admin
                && (!entry.admin || entry.pending)
                && last_admin(&state.web_entries, &hash)
            {
                return Err(StoreError::LastAdminEntry);
            }
            let Some(held) = state.web_entries.get_mut(&hash.0) else {
                return Err(StoreError::Backend(
                    "web.email_changed names an entry the tenant does not hold".to_owned(),
                ));
            };
            let moved = held.user != entry.user || !held.admin || held.pending;
            held.user = entry.user;
            held.admin = entry.admin;
            held.pending = entry.pending;
            held.added_by = entry.added_by;
            state.web_sessions.retain(|_, s| s.email_hash != hash);
            fold_admin_standing(state, hash.0, at, moved);
        }
        MetadataFold::WebEmailAccepted {
            email_hash,
            user,
            admin,
        } => {
            match state.web_entries.get_mut(&email_hash.0) {
                Some(held) if held.pending && held.user == user && held.admin == admin => {
                    held.pending = false;
                }
                _ => {
                    return Err(StoreError::Backend(
                        "web.email_accepted names no pending entry of this user".to_owned(),
                    ));
                }
            }
            fold_admin_standing(state, email_hash.0, at, true);
        }
        MetadataFold::WebEmailRemoved {
            email_hash,
            keep_an_admin,
        } => {
            if keep_an_admin && last_admin(&state.web_entries, &email_hash) {
                return Err(StoreError::LastAdminEntry);
            }
            if state.web_entries.remove(&email_hash.0).is_none() {
                return Err(StoreError::Backend(
                    "web.email_removed names an entry the tenant does not hold".to_owned(),
                ));
            }
            state.admin_since.remove(&email_hash.0);
            state.web_sessions.retain(|_, s| s.email_hash != email_hash);
        }
        MetadataFold::QuotaSet {
            user_root,
            quota,
            limit,
        } => {
            let overrides = state.user_quotas.entry(user_root).or_default();
            match limit {
                Some(limit) => {
                    overrides.insert(quota, limit);
                }
                None => {
                    overrides.remove(&quota);
                }
            }
        }
        MetadataFold::AccountProfileSet {
            user_root,
            profile,
            overrides,
        } => {
            match profile {
                Some(profile) => {
                    state.account_profiles.insert(user_root, profile);
                }
                None => {
                    state.account_profiles.remove(&user_root);
                }
            }
            state
                .user_quotas
                .insert(user_root, overrides.into_iter().collect());
        }
        MetadataFold::UserDisabled { user } => {
            // The last live admin person is never disabled, on any surface
            // (ADR-0097 d25).
            if last_admin_person(&state.web_entries, &user) {
                return Err(StoreError::LastAdminEntry);
            }
            let mut ended = Vec::new();
            for entry in state.web_entries.values_mut().filter(|e| e.user == user) {
                entry.disabled_at = Some(at.clone());
                ended.push(entry.email.digest());
            }
            state
                .web_sessions
                .retain(|_, s| !ended.contains(&s.email_hash));
        }
        MetadataFold::UserEnabled { user } => {
            for entry in state.web_entries.values_mut().filter(|e| e.user == user) {
                entry.disabled_at = None;
            }
        }
        MetadataFold::DeletionRequested { user } => {
            let pending = state
                .deletion_requests
                .get(&user)
                .is_some_and(|(_, closed)| closed.is_none());
            if !pending {
                state.deletion_requests.insert(user, (at.clone(), None));
            }
        }
        MetadataFold::DeletionClosed { user } => {
            if let Some((_, closed)) = state.deletion_requests.get_mut(&user) {
                *closed = Some(at.clone());
            }
        }
        MetadataFold::CrewCreated(crew) => {
            require_free_name(
                state.crews.values().map(|c| &c.name),
                NamedKind::Crew,
                &crew.name,
            )?;
            state.crews.insert(crew.crew_id, crew);
        }
        MetadataFold::CrewUpdated(crew) => {
            let Some(held) = state.crews.get_mut(&crew.crew_id) else {
                return Err(StoreError::Backend(format!(
                    "crew {} is not held by this tenant",
                    crew.crew_id
                )));
            };
            if held.name != crew.name {
                return Err(StoreError::Backend(format!(
                    "crew {}'s name never changes",
                    crew.crew_id
                )));
            }
            held.charter_uri = crew.charter_uri;
            held.external_manager = crew.external_manager;
        }
        MetadataFold::WorkspaceCrewUpdated {
            workspace_id,
            crew_id,
        } => {
            require_crew(state, Some(crew_id))?;
            let Some(workspace) = state.workspaces.get_mut(&workspace_id) else {
                return Err(StoreError::Backend(format!(
                    "workspace {workspace_id} is not held by this tenant"
                )));
            };
            workspace.crew_id = Some(crew_id);
        }
        MetadataFold::WorkspaceModeSet {
            workspace_id,
            in_progress,
            held_free,
        } => {
            if state
                .memories
                .values()
                .any(|m| m.status == MemoryStatus::Held && held_free.contains(&m.workspace_id))
            {
                return Err(StoreError::HeldRemaining);
            }
            let Some(workspace) = state.workspaces.get_mut(&workspace_id) else {
                return Err(StoreError::Backend(format!(
                    "workspace {workspace_id} is not held by this tenant"
                )));
            };
            workspace.in_progress = in_progress;
        }
        MetadataFold::NamesAssigned(naming) => {
            assign_names_fold(state, tenant_id, &naming)?;
        }
        MetadataFold::KeyIssued(mut key) => {
            if state.keys_at_tip {
                key.binding = oml_domain::binding::KeyBinding::default();
            }
            // api_keys_connector_has_no_hash (ADR-0031 d7).
            if key.credential == Credential::Connection && key.key_hash.is_some() {
                return Err(StoreError::Backend(format!(
                    "connector key {} carries a hash; a connector key has no value",
                    key.key_id
                )));
            }
            // api_keys_admin_key_has_no_limits (0046; ADR-0079 d1).
            if key.role == Role::Admin
                && (key.expiry.is_some() || key.requests_per_minute.is_some())
            {
                return Err(StoreError::Backend(format!(
                    "admin key {} carries a limit; an admin key has no expiry and no rate",
                    key.key_id
                )));
            }
            if let Some(name) = &key.name {
                require_free_name(
                    state.keys.values().filter_map(|k| k.name.as_ref()),
                    NamedKind::Key,
                    name,
                )?;
            }
            require_crew(state, key.crew_id)?;
            if let Some(root) = key.user
                && !state.workspaces.contains_key(&root)
            {
                return Err(StoreError::Backend(format!(
                    "key {}'s user root {root} is not held by this tenant",
                    key.key_id
                )));
            }
            state.access.insert(
                key.key_id,
                KeyAccess {
                    issued_seq: seq,
                    grants: Vec::new(),
                    denials: Vec::new(),
                    lift_epochs: Vec::new(),
                    public_nodes: Vec::new(),
                },
            );
            key.issued_seq = seq;
            state.keys.insert(key.key_id, key);
        }
        MetadataFold::KeyRelinked {
            key_id,
            from_root,
            to_root,
            relink,
        } => {
            // As the Postgres guard: a key accepted-linked to `from_root`,
            // and a user root to pass it to (S6).
            if !state.workspaces.get(&to_root).is_some_and(|w| w.user_root) {
                return Err(StoreError::Backend(format!(
                    "root {to_root} is not a user root of this tenant"
                )));
            }
            let Some(key) = state
                .keys
                .get_mut(&key_id)
                .filter(|k| k.linked_user == Some(from_root))
            else {
                return Err(StoreError::Backend(format!(
                    "key {key_id} is not linked to root {from_root}"
                )));
            };
            key.linked_user = Some(to_root);
            // A reversal keeps the window the re-link held the key, from
            // the earliest re-link a reversal returned (S11; the fix lane's
            // reading F2), as the Postgres fold does.
            if relink.is_none()
                && let Some(old) = &key.relinked
            {
                let from = key.relink_window.map_or(old.seq, |(f, _)| f.min(old.seq));
                key.relink_window = Some((from, seq));
            }
            key.relinked =
                relink.map(|(from, act_id)| crate::types::KeyRelink { seq, from, act_id });
        }
        MetadataFold::KeyIssuerRelinked {
            key_id,
            from,
            to,
            relink,
        } => {
            let Some(key) = state
                .keys
                .get_mut(&key_id)
                .filter(|k| k.issuer_person.as_ref() == Some(&from))
            else {
                return Err(StoreError::Backend(format!(
                    "key {key_id} has no issuer person {}",
                    from.as_str()
                )));
            };
            key.issuer_person = Some(to);
            key.relinked =
                relink.map(|(from, act_id)| crate::types::KeyRelink { seq, from, act_id });
        }
        // Both limits take the event's values; a key the tenant does not
        // hold, a revoked key, a session key and an admin key are refused,
        // as the store's guarded update refuses them (ADR-0079 d5).
        // The link takes the event's root; a key that is not a live tenant
        // bearer key used by a person, or a root that is not a user root, are
        // refused (an admin key used by a person is linkable, the operator's
        // decision of 2026-11-19), as the store's guarded update refuses them
        // (ADR-0085 d16).
        MetadataFold::KeyLinked {
            key_id,
            user_root,
            accepted,
        } => {
            // As the Postgres guard: a link names a live tenant key that
            // holds no link and none pending, and a user root; an unlink
            // ends a link or a pending one (ADR-0085 d16, the operator's
            // decision of 2026-11-19).
            let root_ok =
                user_root.is_none_or(|r| state.workspaces.get(&r).is_some_and(|w| w.user_root));
            let Some(key) = state.keys.get_mut(&key_id).filter(|k| match user_root {
                Some(_) => {
                    root_ok
                        && k.revoked_at.is_none()
                        && k.credential == Credential::Bearer
                        && k.used_by == oml_domain::UsedBy::Person
                        && k.user.is_none()
                        && k.linked_user.is_none()
                        && k.link_pending.is_none()
                }
                None => k.linked_user.is_some() || k.link_pending.is_some(),
            }) else {
                return Err(StoreError::Backend(format!(
                    "key {key_id} cannot take this link: not a live unlinked tenant key used by a person, the root is not a user root, or there is no link to end"
                )));
            };
            if accepted || user_root.is_none() {
                key.linked_user = user_root;
                key.link_pending = None;
            } else {
                key.link_pending = user_root;
            }
        }
        MetadataFold::KeyLinkAccepted { key_id, user_root } => {
            // As the Postgres guard: the pending link names this root and
            // the key is live (ADR-0085 d16).
            let Some(key) = state.keys.get_mut(&key_id).filter(|k| {
                k.revoked_at.is_none()
                    && k.link_pending == Some(user_root)
                    && k.linked_user.is_none()
            }) else {
                return Err(StoreError::Backend(format!(
                    "key {key_id} has no live link pending to this root"
                )));
            };
            key.linked_user = Some(user_root);
            key.link_pending = None;
        }
        MetadataFold::KeyRotated {
            key_id,
            key_hash,
            previous,
        } => {
            let Some(key) = state
                .keys
                .get_mut(&key_id)
                .filter(|k| k.revoked_at.is_none() && k.credential == Credential::Bearer)
            else {
                return Err(StoreError::Backend(format!(
                    "key {key_id} is not a live bearer key of this tenant"
                )));
            };
            key.key_hash = Some(key_hash);
            match previous {
                Some(previous) => {
                    state.previous_hashes.insert(key_id, previous);
                }
                None => {
                    state.previous_hashes.remove(&key_id);
                }
            }
        }
        MetadataFold::KeyConverted { key_id } => {
            let Some(key) = state.keys.get_mut(&key_id).filter(|k| {
                k.revoked_at.is_none()
                    && k.credential == Credential::Bearer
                    && k.role == Role::Admin
            }) else {
                return Err(StoreError::Backend(format!(
                    "key {key_id} is not a live admin bearer key of this tenant"
                )));
            };
            key.role = Role::Maintenance;
            // The role's request rate, a placeholder (ADR-0097 d18).
            key.requests_per_minute = Some(crate::app::MAINTENANCE_REQUESTS_PER_MINUTE);
        }
        MetadataFold::KeyLimitsSet {
            key_id,
            expiry,
            requests_per_minute,
        } => {
            let Some(key) = state.keys.get_mut(&key_id).filter(|k| {
                k.revoked_at.is_none()
                    && k.credential != Credential::Session
                    && k.role != Role::Admin
            }) else {
                return Err(StoreError::Backend(format!(
                    "key {key_id} is not a live bearer or connector key of this tenant, or is an admin key"
                )));
            };
            key.expiry = expiry;
            key.requests_per_minute = requests_per_minute;
        }
        MetadataFold::KeyBindingSet { key_id, binding } => {
            let Some(key) = state
                .keys
                .get_mut(&key_id)
                .filter(|k| k.revoked_at.is_none())
            else {
                return Err(StoreError::Backend(format!(
                    "key {key_id} is not a live key of this tenant"
                )));
            };
            key.binding = binding;
        }
        MetadataFold::KeyDefaultSet {
            key_id,
            default_workspace,
        } => {
            if !state.workspaces.contains_key(&default_workspace) {
                return Err(StoreError::Backend(format!(
                    "workspace {default_workspace} is not a node of this tenant"
                )));
            }
            let Some(key) = state
                .keys
                .get_mut(&key_id)
                .filter(|k| k.revoked_at.is_none())
            else {
                return Err(StoreError::Backend(format!(
                    "key {key_id} is not a live key of this tenant"
                )));
            };
            key.default_workspace = Some(default_workspace);
        }
        MetadataFold::GrantIssued { key_id, grant } => {
            require_held(state, key_id, grant.node)?;
            if !matches!(grant.role, Role::Reader | Role::Submitter | Role::Reviewer) {
                return Err(StoreError::Backend(format!(
                    "a grant role is reader, submitter or reviewer, never {}",
                    grant.role.as_str()
                )));
            }
            if let Some(access) = state.access.get_mut(&key_id) {
                access.grants.push(GrantRecord { grant, epoch: seq });
            }
        }
        MetadataFold::KeyDenied {
            key_id,
            denial,
            created_by,
        } => {
            require_held(state, key_id, denial.node)?;
            if let Some(access) = state.access.get_mut(&key_id) {
                access.denials.push(DenialRecord {
                    denial,
                    created_by,
                    epoch: seq,
                });
            }
        }
        // The lifted denial leaves the denials in force; a denial the key
        // does not hold in force, an already lifted one included, is
        // refused, as the store's guarded update refuses it.
        MetadataFold::KeyDenialLifted { key_id, denial_id } => {
            let held = state.access.get_mut(&key_id).and_then(|access| {
                let at = access
                    .denials
                    .iter()
                    .position(|d| d.denial.denial_id == denial_id)?;
                Some((access, at))
            });
            let Some((access, at)) = held else {
                return Err(StoreError::Backend(format!(
                    "denial {denial_id} is not a denial in force on key {key_id} of this tenant"
                )));
            };
            access.denials.remove(at);
            access.lift_epochs.push(seq);
        }
        // The revoked grant confers nothing and moves the epoch; one the
        // key does not hold, an already revoked one included, is refused.
        MetadataFold::GrantRevoked { key_id, grant_id } => {
            let held = state.access.get_mut(&key_id).and_then(|access| {
                let at = access
                    .grants
                    .iter()
                    .position(|g| g.grant.grant_id == grant_id)?;
                Some((access, at))
            });
            let Some((access, at)) = held else {
                return Err(StoreError::Backend(format!(
                    "grant {grant_id} is not a grant in force on key {key_id} of this tenant"
                )));
            };
            access.grants.remove(at);
            access.lift_epochs.push(seq);
        }
        MetadataFold::KeySuspended { key_id, suspension } => {
            let Some(key) = state
                .keys
                .get_mut(&key_id)
                .filter(|k| k.revoked_at.is_none() && k.suspended.is_none())
            else {
                return Err(StoreError::Backend(format!(
                    "key {key_id} is not a live key of this tenant that is not suspended"
                )));
            };
            key.suspended = Some(suspension);
        }
        MetadataFold::KeySuspensionLifted { key_id } => {
            let Some(key) = state
                .keys
                .get_mut(&key_id)
                .filter(|k| k.suspended.is_some())
            else {
                return Err(StoreError::Backend(format!(
                    "key {key_id} is not a suspended key of this tenant"
                )));
            };
            key.suspended = None;
        }
        MetadataFold::ConnectCodeVoided { key_id, code_id } => {
            let Some(code) = state.connect_codes.get_mut(&code_id).filter(|c| {
                c.key_id == key_id && c.redeemed_at.is_none() && c.voided_seq.is_none()
            }) else {
                return Err(StoreError::Backend(format!(
                    "code {code_id} is not an unredeemed live code of key {key_id}"
                )));
            };
            code.voided_seq = Some(seq);
        }
        // The row stays as history, stamped with the event's `at`, as the
        // store's guarded update stamps it; a key the tenant does not hold,
        // or one already revoked, is refused.
        MetadataFold::KeyRevoked { key_id } => {
            let Some(key) = state
                .keys
                .get_mut(&key_id)
                .filter(|k| k.revoked_at.is_none())
            else {
                return Err(StoreError::Backend(format!(
                    "key {key_id} is not a live key of this tenant"
                )));
            };
            key.revoked_at = Some(at.clone());
            // Its unredeemed codes are voided in this commit (ADR-0031 d8).
            for code in state
                .connect_codes
                .values_mut()
                .filter(|c| c.key_id == key_id && c.redeemed_at.is_none() && c.voided_seq.is_none())
            {
                code.voided_seq = Some(seq);
            }
        }
        MetadataFold::ConnectCodeIssued { code, voids } => {
            if !state.keys.contains_key(&code.key_id) {
                return Err(StoreError::Backend(format!(
                    "key {} is not held by this tenant",
                    code.key_id
                )));
            }
            if state.connect_codes.contains_key(&code.code_id)
                || state
                    .connect_codes
                    .values()
                    .any(|c| c.code_hash == code.code_hash)
            {
                return Err(StoreError::Backend(format!(
                    "connect code {} is held already",
                    code.code_id
                )));
            }
            let unredeemed = state
                .connect_codes
                .values()
                .find(|c| {
                    c.key_id == code.key_id && c.redeemed_at.is_none() && c.voided_seq.is_none()
                })
                .map(|c| c.code_id);
            if unredeemed != voids {
                return Err(StoreError::ConnectCodeMoved {
                    key_id: code.key_id,
                });
            }
            void_unopened_codes(state, code.key_id, seq);
            state.connect_codes.insert(
                code.code_id,
                ConnectCodeRecord {
                    code_id: code.code_id,
                    key_id: code.key_id,
                    code_hash: code.code_hash,
                    expires_at: code.expires_at,
                    issued_seq: seq,
                    redeemed_at: None,
                    voided_seq: None,
                },
            );
        }
        MetadataFold::ConnectionOpened {
            connection_id,
            replaces,
            auth_code_hash,
            tokens,
        } => {
            // Every refusal of an opening is one typed refusal, as the
            // store's conditional update is one statement (ADR-0031 d10).
            let not_openable = StoreError::ConnectionNotOpenable { connection_id };
            let Some(connection) = state.connections.get(&connection_id) else {
                return Err(not_openable);
            };
            let (key_id, code_id) = (connection.key_id, connection.code_id);
            if connection_transition(connection.state, ConnectionAct::Exchange).is_err() {
                return Err(not_openable);
            }
            // The exchange's update matches the row by the presented code's
            // digest (postgres-schema.md `oauth_connections`; ADR-0031 d10).
            if connection.auth_code_hash != Some(auth_code_hash) {
                return Err(not_openable);
            }
            // The exchange redeems the authorization code once and before
            // its expiry, as the store's conditional update does
            // (postgres-schema.md `oauth_connections`; ADR-0031 d10).
            if connection.auth_code_redeemed_at.is_some()
                || connection
                    .auth_code_expires_at
                    .as_ref()
                    .is_none_or(|expires| expires.as_str() <= at.as_str())
            {
                return Err(not_openable);
            }
            // Connect takes no chain lock, so the code's voiding is read
            // here, under it: a mint or revocation since Connect ends the
            // connection at the exchange (ADR-0031 d8).
            if state
                .connect_codes
                .get(&code_id)
                .is_none_or(|c| c.voided_seq.is_some())
            {
                return Err(not_openable);
            }
            // The key's state is read under the chain lock, so no
            // connection opens after its key's key.revoked (ADR-0031 d11).
            if !state
                .keys
                .get(&key_id)
                .is_some_and(|k| k.revoked_at.is_none())
            {
                return Err(not_openable);
            }
            let open = state
                .connections
                .values()
                .find(|c| c.key_id == key_id && c.state == ConnectionState::Open)
                .map(|c| c.connection_id);
            if open != replaces {
                return Err(not_openable);
            }
            require_free_tokens(state, &tokens)?;
            if let Some(earlier) = open.and_then(|id| state.connections.get_mut(&id)) {
                earlier.state = ConnectionState::Revoked(RevokedCause::Replaced);
                earlier.revoked_seq = Some(seq);
            }
            if let Some(connection) = state.connections.get_mut(&connection_id) {
                connection.state = ConnectionState::Open;
                connection.opened_seq = Some(seq);
                connection.auth_code_redeemed_at = Some(at.clone());
            }
            insert_tokens(state, connection_id, tokens, at);
        }
        MetadataFold::ConnectionRevoked {
            connection_id,
            cause,
        } => {
            let act = match cause {
                RevokedCause::Admin => ConnectionAct::AdminRevoke,
                RevokedCause::RefreshReuse => ConnectionAct::RefreshReuse,
                RevokedCause::CodeReuse => ConnectionAct::CodeReuse,
                RevokedCause::Replaced => {
                    return Err(StoreError::Backend(
                        "only a newer connection.opened replaces a connection".to_owned(),
                    ));
                }
            };
            let Some(connection) = state.connections.get_mut(&connection_id) else {
                return Err(StoreError::Backend(format!(
                    "connection {connection_id} is not held by this tenant"
                )));
            };
            connection.state = connection_transition(connection.state, act)
                .map_err(|e| StoreError::Backend(e.to_string()))?;
            connection.revoked_seq = Some(seq);
            let key_id = connection.key_id;
            void_unopened_codes(state, key_id, seq);
        }
        MetadataFold::MemoryHeld {
            memory,
            enqueue,
            findings,
            imported,
        } => {
            require_free_ordinal(state, &memory)?;
            if let Some(imported) = imported {
                // ADR-0084 I14: the import's row and the provenance in the
                // write's own commit.
                if !state.imports.contains_key(&imported.import_id) {
                    return Err(StoreError::Backend(format!(
                        "import {} is not held",
                        imported.import_id
                    )));
                }
                if !state
                    .import_versions
                    .iter()
                    .any(|(id, v)| *id == imported.import_id && v.memory_id == memory.memory_id)
                {
                    state.import_versions.push((
                        imported.import_id,
                        crate::types::ImportedVersion {
                            memory_id: memory.memory_id,
                            source_artifact_id: imported.source_artifact_id.clone(),
                            source_version: imported.source_version,
                            outcome: imported.outcome.clone(),
                            provenance: imported.provenance.clone(),
                        },
                    ));
                }
                state
                    .import_provenance
                    .insert(memory.memory_id, imported.provenance.clone());
            }
            for mut f in findings.into_vec() {
                f.event_seq = Some(seq);
                state.findings.push((memory.memory_id, f));
            }
            if let Some(root) = key_account(state, &memory.author_key_id) {
                // Counted on the day of the row's own clock read, which
                // the month's stored versions are read by (ADR-0071 d2).
                let day = oml_domain::usage::day_of(&memory.created_at).to_owned();
                state.activity.entry((root, day)).or_default().0 += 1;
            }
            if enqueue {
                state.queue.push(QueueEntry {
                    memory_id: memory.memory_id,
                    claimed_by: None,
                });
            }
            state
                .by_workspace
                .entry(memory.workspace_id)
                .or_default()
                .insert(memory.memory_id);
            state.memories.insert(memory.memory_id, memory);
        }
        MetadataFold::MemoryPromoted {
            memory_id,
            approval,
        } => {
            // The double has no schema before 0044: a promotion with no
            // approval is refused, as the store refuses it (ADR-0077 d6).
            if approval.is_none() {
                return Err(StoreError::ApprovalMissing { memory_id });
            }
            if let Some(promoted) = state.memories.get(&memory_id).cloned() {
                // One served tip per claim: any other tip refuses the
                // commit, as `memories_served_tip` does (ADR-0025 d10).
                if state.memories.values().any(|m| {
                    m.memory_id != memory_id
                        && m.workspace_id == promoted.workspace_id
                        && m.claim_key == promoted.claim_key
                        && m.is_tip
                        && m.status == MemoryStatus::Promoted
                }) {
                    return Err(StoreError::Backend(format!(
                        "claim_key {:?} already has a served tip in this workspace",
                        promoted.claim_key
                    )));
                }
                if let Some(memory) = state.memories.get_mut(&memory_id) {
                    memory.status = MemoryStatus::Promoted;
                    memory.is_tip = true;
                    memory.promoted_at = Some(at.clone());
                    memory.approval = approval;
                }
            }
            state.queue.retain(|e| e.memory_id != memory_id);
        }
        MetadataFold::MemoryRejected { memory_id } => {
            if let Some(memory) = state.memories.get_mut(&memory_id) {
                memory.status = MemoryStatus::Rejected;
                memory.decided_at = Some(at.clone());
            }
            state.queue.retain(|e| e.memory_id != memory_id);
        }
        MetadataFold::MemoryWithdrawn { memory_id } => {
            if let Some(memory) = state.memories.get_mut(&memory_id) {
                memory.status = MemoryStatus::Withdrawn;
                memory.decided_at = Some(at.clone());
            }
            state.queue.retain(|e| e.memory_id != memory_id);
        }
        MetadataFold::MemoryDemoted {
            memory_id,
            restored,
            reopened,
        } => {
            // The compare-and-set PostgreSQL's fold makes (ADR-0089 d16).
            let Some(demoted) = state.memories.get(&memory_id).cloned() else {
                return Err(StoreError::TipMoved {
                    replaced: memory_id,
                });
            };
            let below = |r: &MemoryRecord| {
                r.workspace_id == demoted.workspace_id
                    && r.claim_key == demoted.claim_key
                    && r.version < demoted.version
                    && r.status == MemoryStatus::Promoted
            };
            let greatest_below = state
                .memories
                .values()
                .filter(|r| below(r))
                .max_by_key(|r| r.version)
                .map(|r| r.memory_id);
            let cas = demoted.status == MemoryStatus::Promoted
                && match restored {
                    Some(r) => {
                        demoted.is_tip
                            && greatest_below == Some(r)
                            && state.memories.get(&r).is_some_and(|m| !m.is_tip)
                    }
                    None => !demoted.is_tip || greatest_below.is_none(),
                };
            // What the demotion reopens, compare-and-set too (#474): the
            // version it replaces, still promoted, with the end it had
            // before a ratification ended it.
            let reopenable = demoted.replaces.and_then(|r| {
                state
                    .memories
                    .get(&r)
                    .filter(|m| m.status == MemoryStatus::Promoted)
                    .and_then(|_| state.valid_until_before.get(&r))
                    .map(|before| (r, before.clone()))
            });
            let cas = cas && reopenable == reopened;
            if !cas {
                return Err(StoreError::TipMoved {
                    replaced: memory_id,
                });
            }
            if let Some(memory) = state.memories.get_mut(&memory_id) {
                memory.status = MemoryStatus::Demoted;
                memory.is_tip = false;
            }
            // The version it replaced, still promoted, gets back the end it
            // had before this version's ratification, tip or not (ADR-0089
            // d16, note of 2026-11-18).
            if let Some((replaced, before)) = reopened {
                state.valid_until_before.remove(&replaced);
                if let Some(memory) = state.memories.get_mut(&replaced) {
                    memory.valid.until = before;
                }
            }
            if let Some(r) = restored
                && let Some(memory) = state.memories.get_mut(&r)
            {
                memory.is_tip = true;
            }
        }
        MetadataFold::ClaimErased { memory_ids } => {
            // The compare-and-set: the ids are one claim's versions, and
            // that claim holds no version they leave out (ADR-0089 d16).
            let first = memory_ids.first().copied().unwrap_or_default();
            let Some(named) = state.memories.get(&first).cloned() else {
                return Err(StoreError::TipMoved { replaced: first });
            };
            let claim: BTreeSet<Uuid> = state
                .memories
                .values()
                .filter(|m| m.workspace_id == named.workspace_id && m.claim_key == named.claim_key)
                .map(|m| m.memory_id)
                .collect();
            let ids: BTreeSet<Uuid> = memory_ids.iter().copied().collect();
            if claim != ids {
                return Err(StoreError::TipMoved { replaced: first });
            }
            // The body and what derives from it go; the digest, title,
            // attribution and lineage stay (ADR-0005 d2, d5).
            for id in &ids {
                if let Some(memory) = state.memories.get_mut(id) {
                    memory.status = MemoryStatus::Erased;
                    memory.is_tip = false;
                    memory.body = String::new();
                    if let Some(g) = memory.guardrail.as_mut() {
                        g.rule = None;
                    }
                    memory.format.search_text = None;
                    memory.format.search_text_by = None;
                    // A skill's name and description and a document's
                    // title stay, signed in the submission as the title is
                    // (ADR-0005 d3, note of 2026-11-18).
                }
            }
            state.queue.retain(|e| !ids.contains(&e.memory_id));
            // The erasure an import's erasure notice asked for clears it
            // (ADR-0084 d13; decision 8 of 2026-11-29).
            for n in &mut state.notices {
                if n.kind == oml_domain::notice::NoticeKind::ImportErasure
                    && n.dismissed_at.is_none()
                    && n.detail
                        .get("artifact_id")
                        .and_then(serde_json::Value::as_str)
                        .and_then(|a| Uuid::parse_str(a).ok())
                        .is_some_and(|a| ids.contains(&a))
                {
                    n.dismissed_at = Some(at.clone());
                }
            }
        }
        MetadataFold::SourceChecked { memory_id, check } => {
            if let Some(memory) = state.memories.get_mut(&memory_id) {
                memory.source_check = Some(Box::new(check));
            }
        }
        MetadataFold::FindingsRecorded {
            scanned_under,
            versions,
        } => {
            for v in versions {
                if let Some(memory) = state.memories.get_mut(&v.memory_id)
                    && memory.status == MemoryStatus::Held
                {
                    memory.scanned_under.clone_from(&scanned_under);
                    if memory.scan_finding.is_none() {
                        memory.scan_finding = v.summary;
                    }
                    // A finding the list holds by class, rule and field
                    // stays as first recorded (scan_findings_one); a
                    // migrated one with no field stands for one place of
                    // its class and rule, the first this rescan finds.
                    let mut taken: Vec<(String, String)> = Vec::new();
                    for mut f in v.findings {
                        let placeless = state
                            .findings
                            .iter()
                            .filter(|(id, g)| {
                                *id == v.memory_id
                                    && g.class == f.class
                                    && g.rule == f.rule
                                    && g.field.is_none()
                            })
                            .count();
                        let key = (f.class.clone(), f.rule.clone());
                        let seen = taken.iter().filter(|k| **k == key).count();
                        taken.push(key);
                        let held = seen < placeless
                            || state.findings.iter().any(|(id, g)| {
                                *id == v.memory_id
                                    && g.class == f.class
                                    && g.rule == f.rule
                                    && g.field == f.field
                            });
                        if !held {
                            f.event_seq = Some(seq);
                            state.findings.push((v.memory_id, f));
                        }
                    }
                }
            }
        }
        MetadataFold::TipSuperseded {
            successor,
            replaced,
            replaced_valid_until,
            approval,
        } => {
            // The compare-and-set: the successor is held and replaces
            // `replaced`, which is still the promoted tip under the
            // successor's own workspace and claim_key; anything else writes
            // nothing (ADR-0025 d10).
            let cas = match (
                state.memories.get(&successor),
                state.memories.get(&replaced),
            ) {
                (Some(s), Some(t)) => {
                    s.status == MemoryStatus::Held
                        && s.replaces == Some(replaced)
                        && t.workspace_id == s.workspace_id
                        && t.claim_key == s.claim_key
                        && t.is_tip
                        && t.status == MemoryStatus::Promoted
                }
                _ => false,
            };
            if !cas {
                return Err(StoreError::TipMoved { replaced });
            }
            // memories_valid_time_ends: an end at or before the replaced
            // version's start is refused, and nothing moves (proposed
            // ADR-0059 d4, d11).
            if let (Some(end), Some(target)) =
                (&replaced_valid_until, state.memories.get(&replaced))
                && target
                    .valid
                    .from
                    .as_ref()
                    .is_some_and(|f| f.unix_micros() >= end.unix_micros())
            {
                return Err(StoreError::Backend(
                    "memories_valid_time_ends: the end is not after the start".to_owned(),
                ));
            }
            if approval.is_none() {
                return Err(StoreError::ApprovalMissing {
                    memory_id: successor,
                });
            }
            if let Some(target) = state.memories.get_mut(&replaced) {
                target.is_tip = false;
                if let Some(end) = replaced_valid_until {
                    state
                        .valid_until_before
                        .insert(replaced, target.valid.until.clone());
                    target.valid.until = Some(*end);
                }
            }
            if let Some(memory) = state.memories.get_mut(&successor) {
                memory.status = MemoryStatus::Promoted;
                memory.is_tip = true;
                memory.promoted_at = Some(at.clone());
                memory.approval = approval;
            }
            state.queue.retain(|e| e.memory_id != successor);
        }
        MetadataFold::TransitionProposed(proposal) => {
            propose_transition_fold(state, seq, proposal)?;
        }
        MetadataFold::ReleaseProposed(boxed) => release_proposed_fold(state, seq, at, *boxed)?,
        MetadataFold::ReleaseRatified {
            release_id,
            label,
            publisher_key_id,
            publisher_person,
            ends_repoint,
            gates,
        } => {
            use oml_domain::release::ReleaseState;
            let (row, _) = release_row(state, release_id, ReleaseState::Proposed)?;
            let workspace_id = row.workspace_id;
            if state.releases.values().any(|(r, _)| {
                r.workspace_id == workspace_id && r.label.as_deref() == Some(label.as_str())
            }) {
                return Err(StoreError::Backend(format!(
                    "release label {label} is held already on workspace {workspace_id}"
                )));
            }
            let (row, _) = state.releases.get_mut(&release_id).expect("checked");
            row.state = ReleaseState::Published;
            row.label = Some(label);
            row.publisher_key_id = Some(publisher_key_id);
            row.publisher_person = publisher_person;
            row.published_at = Some(at.clone());
            row.published_seq = Some(seq);
            for g in gates {
                upsert_gate(state, release_id, g);
            }
            let ended = state.release_pointers.remove(&workspace_id);
            if ended.and_then(|p| p.fix_id) != ends_repoint {
                return Err(StoreError::Backend(format!(
                    "the publish names re-point fix {ends_repoint:?}, the store holds another"
                )));
            }
            if let Some(fix_id) = ends_repoint
                && let Some(f) = state
                    .fixes
                    .get_mut(&fix_id)
                    .filter(|f| f.state == crate::types::FixState::Unconfirmed)
            {
                f.state = crate::types::FixState::Superseded;
                f.superseded_by = Some(release_id);
                f.settled_at = Some(at.clone());
            }
        }
        MetadataFold::TestRunRecorded(boxed) => {
            let (run, gate) = *boxed;
            if state.test_runs.contains_key(&run.run_id) {
                return Err(StoreError::Backend(format!(
                    "test run {} is held already",
                    run.run_id
                )));
            }
            if let Some(root) = run.user_root {
                *state
                    .test_run_meter
                    .entry((root, oml_domain::usage::day_of(at).to_owned()))
                    .or_default() += 1;
            }
            let cutoff = at.unix_micros()
                - oml_domain::test_case::RESULT_RETENTION_DAYS * 86_400 * 1_000_000;
            state
                .test_runs
                .retain(|_, r| r.created_at.unix_micros() >= cutoff);
            let mut run = run;
            run.created_at = at.clone();
            if let Some((release_id, record)) = gate {
                upsert_gate(state, release_id, record);
            }
            state.test_runs.insert(run.run_id, run);
        }
        MetadataFold::ImpactReported(boxed) => {
            let (report, gate) = *boxed;
            let release_id = report.release_id;
            let mut report = report;
            report.computed_at = at.clone();
            state
                .impact_reports
                .insert((release_id, report.scope_digest.clone()), report);
            if let Some(record) = gate {
                upsert_gate(state, release_id, record);
            }
        }
        MetadataFold::GateOverridden { release_id, record } => {
            let held = state
                .release_gates
                .get(&release_id)
                .is_some_and(|g| g.iter().any(|g| g.gate == record.gate));
            if !held {
                return Err(StoreError::Backend(format!(
                    "release {release_id} holds no {} gate to override",
                    record.gate.as_str()
                )));
            }
            upsert_gate(state, release_id, record);
        }
        MetadataFold::GatesProposed(mut proposal) => {
            if state
                .gate_lists
                .iter()
                .any(|p| p.proposal_id == proposal.proposal_id)
            {
                return Err(StoreError::Backend(format!(
                    "gate-list proposal {} is held already",
                    proposal.proposal_id
                )));
            }
            proposal.proposed_at = at.clone();
            state.gate_lists.push(proposal);
        }
        MetadataFold::GatesSet {
            proposal_id,
            ratifier_key_id,
        } => {
            let Some(p) = state
                .gate_lists
                .iter_mut()
                .find(|p| p.proposal_id == proposal_id && p.pending())
            else {
                return Err(StoreError::Backend(format!(
                    "gate-list proposal {proposal_id} is not pending"
                )));
            };
            p.ratified = true;
            p.ratifier_key_id = Some(ratifier_key_id);
            p.ratified_at = Some(at.clone());
        }
        MetadataFold::GatesEnded {
            proposal_id,
            end,
            key_id,
        } => {
            let Some(p) = state
                .gate_lists
                .iter_mut()
                .find(|p| p.proposal_id == proposal_id && p.pending())
            else {
                return Err(StoreError::Backend(format!(
                    "gate-list proposal {proposal_id} is not pending"
                )));
            };
            p.ended = Some(end);
            p.ended_by_key_id = Some(key_id);
        }
        MetadataFold::TransitionEnded {
            transition_id,
            end,
            key_id: _,
        } => {
            let Some((_, row)) = state.transitions.get_mut(&transition_id) else {
                return Err(StoreError::Backend(format!(
                    "transition {transition_id} is not held"
                )));
            };
            if row.state != TransitionState::Pending {
                return Err(StoreError::TransitionStale {
                    transition_id,
                    workspace_id: row.workspace_id,
                    from: row.from,
                    to: row.to,
                });
            }
            row.state = match end {
                crate::types::ProposalEnd::Withdrawn => TransitionState::Withdrawn,
                crate::types::ProposalEnd::Rejected => TransitionState::Rejected,
            };
        }
        MetadataFold::ReleaseWithdrawn {
            release_id,
            by_key_id,
            by_person,
            reason,
            loosens_guardrail,
        } => {
            use oml_domain::release::ReleaseState;
            release_row(state, release_id, ReleaseState::Published)?;
            let (row, _) = state.releases.get_mut(&release_id).expect("checked");
            row.state = ReleaseState::Withdrawn;
            row.withdrawn_by_key_id = Some(by_key_id);
            row.withdrawn_by_person = by_person;
            row.withdrawn_at = Some(at.clone());
            row.withdraw_reason = reason;
            row.loosens_guardrail = loosens_guardrail;
            let workspace_id = row.workspace_id;
            if state
                .release_pointers
                .get(&workspace_id)
                .is_some_and(|p| p.release_id == release_id)
                && let Some(ended) = state.release_pointers.remove(&workspace_id)
                && let Some(fix_id) = ended.fix_id
            {
                settle_ended_repoint(state, fix_id, release_id, at);
            }
        }
        MetadataFold::ReleaseAcknowledged {
            release_id,
            by_key_id,
            by_person,
        } => {
            use oml_domain::release::ReleaseState;
            let (row, _) = release_row(state, release_id, ReleaseState::Withdrawn)?;
            if !row.awaits_acknowledgement() {
                return Err(StoreError::Backend(format!(
                    "release {release_id} has no loosening withdrawal to acknowledge"
                )));
            }
            let (row, _) = state.releases.get_mut(&release_id).expect("checked");
            row.acknowledged_by_key_id = Some(by_key_id);
            row.acknowledged_by_person = by_person;
            row.acknowledged_at = Some(at.clone());
        }
        MetadataFold::ReleasePointerSet(pointer) => {
            use oml_domain::release::ReleaseState;
            let (row, _) = release_row(state, pointer.release_id, ReleaseState::Published)?;
            if row.workspace_id != pointer.workspace_id {
                return Err(StoreError::Backend(format!(
                    "release {} is not a release of workspace {}",
                    pointer.release_id, pointer.workspace_id
                )));
            }
            if let (Some(old), Some(new)) = (
                state
                    .release_pointers
                    .get(&pointer.workspace_id)
                    .and_then(|p| p.fix_id),
                pointer.fix_id,
            ) && old != new
            {
                settle_ended_repoint(state, old, new, at);
            }
            state.release_pointers.insert(pointer.workspace_id, pointer);
        }
        MetadataFold::ReleasePointerCleared {
            workspace_id,
            fix_id,
        } => {
            if state
                .release_pointers
                .get(&workspace_id)
                .and_then(|p| p.fix_id)
                != Some(fix_id)
            {
                return Err(StoreError::Backend(format!(
                    "workspace {workspace_id} holds no re-point of fix {fix_id}"
                )));
            }
            state.release_pointers.remove(&workspace_id);
        }
        MetadataFold::ReleaseReinstated { release_id } => {
            use oml_domain::release::ReleaseState;
            release_row(state, release_id, ReleaseState::Withdrawn)?;
            let (row, _) = state.releases.get_mut(&release_id).expect("checked");
            row.state = ReleaseState::Published;
            row.withdrawn_by_key_id = None;
            row.withdrawn_by_person = None;
            row.withdrawn_at = None;
            row.withdraw_reason = None;
            row.loosens_guardrail = false;
            row.acknowledged_by_key_id = None;
            row.acknowledged_by_person = None;
            row.acknowledged_at = None;
        }
        MetadataFold::TransitionRatified {
            transition_id,
            workspace_id,
            to,
            ratifier_key_id,
        } => {
            ratify_transition_fold(state, transition_id, workspace_id, to, ratifier_key_id)?;
        }
        MetadataFold::ClaimEdgeProposed(edge) => {
            require_proposable(state, tenant_id, &edge, at)?;
            let (src, dst) = (edge.src_artifact_id, edge.dst_artifact_id);
            state.claim_edges.insert(edge.edge_id, edge);
            widen_lineage(state, src, dst);
        }
        MetadataFold::ClaimEdgeRatified {
            edge_id,
            ratifier_key_id,
        } => {
            // The compare-and-set: a pending edge of this tenant, else the
            // commit writes nothing, its event included (postgres-schema.md
            // `claim_edges`; ADR-0021 d5).
            let Some(edge) = state
                .claim_edges
                .get(&edge_id)
                .filter(|e| e.state == EdgeState::Pending)
            else {
                return Err(StoreError::EdgeNotPending { edge_id });
            };
            if edge.proposer_key_id == ratifier_key_id {
                return Err(StoreError::Backend(format!(
                    "claim edge {edge_id}'s ratifier is its proposer"
                )));
            }
            if !state.keys.contains_key(&ratifier_key_id) {
                return Err(StoreError::Backend(format!(
                    "key {ratifier_key_id} is not held by this tenant"
                )));
            }
            if let Some(edge) = state.claim_edges.get_mut(&edge_id) {
                edge.state = EdgeState::Ratified;
                edge.ratifier_key_id = Some(ratifier_key_id);
            }
        }
        MetadataFold::BriefEdgeProposed(edge) => {
            // What `brief_edges`' keys and checks refuse, the double
            // refuses (postgres-schema.md `brief_edges`).
            let refuse = |why: String| Err(StoreError::Backend(why));
            if edge.tenant_id != tenant_id || state.brief_edges.contains_key(&edge.edge_id) {
                return refuse(format!(
                    "brief edge {} is not a new edge of this tenant",
                    edge.edge_id
                ));
            }
            if !state.memories.contains_key(&edge.artifact_id)
                || !state.workspaces.contains_key(&edge.workspace_id)
                || !state.keys.contains_key(&edge.proposer_key_id)
            {
                return refuse(format!(
                    "brief edge {} names a row this tenant does not hold",
                    edge.edge_id
                ));
            }
            if edge.state != EdgeState::Pending
                || edge.ratifier_key_id.is_some()
                || edge.ratified_seq.is_some()
                || edge.created_at != *at
            {
                return refuse(format!(
                    "brief edge {} is proposed pending at its event's at",
                    edge.edge_id
                ));
            }
            state.brief_edges.insert(edge.edge_id, edge);
        }
        MetadataFold::BriefEdgeRatified {
            edge_id,
            ratifier_key_id,
        } => {
            let Some(edge) = state
                .brief_edges
                .get(&edge_id)
                .filter(|e| e.state == EdgeState::Pending)
            else {
                return Err(StoreError::EdgeNotPending { edge_id });
            };
            if edge.proposer_key_id == ratifier_key_id || !state.keys.contains_key(&ratifier_key_id)
            {
                return Err(StoreError::Backend(format!(
                    "brief edge {edge_id}'s ratifier is its proposer or not this tenant's key"
                )));
            }
            if let Some(edge) = state.brief_edges.get_mut(&edge_id) {
                edge.state = EdgeState::Ratified;
                edge.ratifier_key_id = Some(ratifier_key_id);
                edge.ratified_seq = Some(seq);
            }
        }
    }
    Ok(())
}

/// A proposed edge the schema admits: one of this tenant's, an id it does
/// not hold yet, both endpoints and the proposer key its own, pending with
/// no ratifier, created at its event's `at` (postgres-schema.md
/// `claim_edges`).
fn require_proposable(
    state: &TenantState,
    tenant_id: Uuid,
    edge: &ClaimEdgeRecord,
    at: &EventTime,
) -> Result<(), StoreError> {
    let refuse = |why: String| Err(StoreError::Backend(why));
    if edge.tenant_id != tenant_id {
        return refuse(format!("claim edge {} names another tenant", edge.edge_id));
    }
    if state.claim_edges.contains_key(&edge.edge_id) {
        return refuse(format!("claim edge {} is already held", edge.edge_id));
    }
    for endpoint in [edge.src_artifact_id, edge.dst_artifact_id] {
        if !state.memories.contains_key(&endpoint) {
            return refuse(format!("version {endpoint} is not held by this tenant"));
        }
    }
    if !state.keys.contains_key(&edge.proposer_key_id) {
        return refuse(format!(
            "key {} is not held by this tenant",
            edge.proposer_key_id
        ));
    }
    if edge.state != EdgeState::Pending || edge.ratifier_key_id.is_some() {
        return refuse(format!(
            "claim edge {} is proposed pending, with no ratifier",
            edge.edge_id
        ));
    }
    if edge.created_at != *at {
        return refuse(format!(
            "claim edge {} is created at its claim_edge.proposed event's at",
            edge.edge_id
        ));
    }
    Ok(())
}

/// The versions one claim edge away from `node`, either way, over every
/// held edge that is not rejected.
fn edge_neighbours(state: &TenantState, node: Uuid) -> impl Iterator<Item = Uuid> + '_ {
    state
        .claim_edges
        .values()
        .filter(|e| e.state != EdgeState::Rejected)
        .filter_map(move |e| {
            if e.src_artifact_id == node {
                Some(e.dst_artifact_id)
            } else if e.dst_artifact_id == node {
                Some(e.src_artifact_id)
            } else {
                None
            }
        })
}

/// The lineage widening of a proposed edge between `src` and `dst`, the
/// reading [`MetadataFold::ClaimEdgeProposed`] names: C is every version
/// connected to either endpoint through claim edges, the new one included;
/// every version that reaches C through `derives_from` ancestry and claim
/// edges, C included, gains the union of C's flattened closures. Each
/// version's stored closure is already the authors of its lineage, so that
/// union is the authors the new edge joins.
fn widen_lineage(state: &mut TenantState, src: Uuid, dst: Uuid) {
    let mut component = BTreeSet::from([src, dst]);
    let mut frontier = vec![src, dst];
    while let Some(node) = frontier.pop() {
        let next: Vec<Uuid> = edge_neighbours(state, node).collect();
        for n in next {
            if component.insert(n) {
                frontier.push(n);
            }
        }
    }
    let mut principals = BTreeSet::new();
    let mut key_ids = BTreeSet::new();
    for id in &component {
        if let Some(m) = state.memories.get(id) {
            principals.extend(m.lineage_principals.iter().cloned());
            key_ids.extend(m.lineage_key_ids.iter().copied());
        }
    }
    // Downstream of C: a version's closure holds C once it derives from a
    // version that does, or shares a claim edge with one.
    let mut reached = component.clone();
    let mut frontier: Vec<Uuid> = component.into_iter().collect();
    while let Some(node) = frontier.pop() {
        let children = state
            .memories
            .values()
            .filter(|m| m.derives_from.contains(&node))
            .map(|m| m.memory_id);
        let next: Vec<Uuid> = children.chain(edge_neighbours(state, node)).collect();
        for n in next {
            if reached.insert(n) {
                frontier.push(n);
            }
        }
    }
    for id in reached {
        if let Some(m) = state.memories.get_mut(&id) {
            let mut p: BTreeSet<String> = m.lineage_principals.drain(..).collect();
            p.extend(principals.iter().cloned());
            m.lineage_principals = p.into_iter().collect();
            let mut k: BTreeSet<Uuid> = m.lineage_key_ids.drain(..).collect();
            k.extend(key_ids.iter().copied());
            m.lineage_key_ids = k.into_iter().collect();
        }
    }
}

/// The fold of `system.names_assigned` within the tenant: each crew record,
/// then each listed workspace and key, which must hold no name yet, named as
/// the event assigns, each workspace pointing at the crew it is listed under.
/// The tenant's own name is the deployment's, applied by the commit
/// (postgres-schema.md folds; ADR-0026 d11).
fn assign_names_fold(
    state: &mut TenantState,
    tenant_id: Uuid,
    naming: &Naming,
) -> Result<(), StoreError> {
    let mut crew_of = BTreeMap::new();
    for crew in &naming.crews {
        require_free_name(
            state.crews.values().map(|c| &c.name),
            NamedKind::Crew,
            &crew.name,
        )?;
        state.crews.insert(
            crew.crew_id,
            CrewRecord {
                crew_id: crew.crew_id,
                tenant_id,
                name: crew.name.clone(),
                charter_uri: crew.charter_uri.clone(),
                external_manager: crew.external_manager.clone(),
            },
        );
        for workspace_id in &crew.workspace_ids {
            crew_of.insert(*workspace_id, crew.crew_id);
        }
    }
    for assignment in &naming.names {
        let id = assignment.id;
        match assignment.kind {
            NamedKind::Tenant if id == tenant_id => {}
            NamedKind::Workspace => {
                let Some(unnamed) = state.unnamed_workspaces.remove(&id) else {
                    return Err(StoreError::Backend(format!(
                        "workspace {id} is not a row without a name"
                    )));
                };
                let workspace = WorkspaceRecord {
                    in_progress: false,
                    public: false,
                    public_act_id: None,
                    workspace_id: id,
                    tenant_id,
                    parent_id: unnamed.parent_id,
                    name: assignment.name.clone(),
                    status: unnamed.status,
                    crew: unnamed.crew,
                    crew_id: crew_of.remove(&id),
                    user_root: false,
                    namespace: None,
                };
                require_universe_root(&workspace)?;
                require_free_name(
                    state
                        .workspaces
                        .values()
                        .filter(|w| w.namespace.is_none())
                        .map(|w| &w.name),
                    NamedKind::Workspace,
                    &workspace.name,
                )?;
                state.workspaces.insert(id, workspace);
            }
            NamedKind::Key => {
                require_free_name(
                    state.keys.values().filter_map(|k| k.name.as_ref()),
                    NamedKind::Key,
                    &assignment.name,
                )?;
                let Some(key) = state.keys.get_mut(&id).filter(|k| k.name.is_none()) else {
                    return Err(StoreError::Backend(format!(
                        "key {id} is not a row without a name"
                    )));
                };
                key.name = Some(assignment.name.clone());
            }
            kind => {
                return Err(StoreError::Backend(format!(
                    "{} {id} is not a row of this tenant's chain to name",
                    kind.as_str()
                )));
            }
        }
    }
    if let Some((workspace_id, _)) = crew_of.pop_first() {
        return Err(StoreError::Backend(format!(
            "a crew record names workspace {workspace_id}, which the event does not name"
        )));
    }
    Ok(())
}

/// Appends one event to `state` if it extends the head, with its fold,
/// idempotency record and outbox row, or refuses it.
/// One account's meters recomputed from the rows by ADR-0071 d2's
/// definitions, the flows of `month`: the double keeps no counters, so it
/// is the definition the Postgres counters are held to.
/// The account a key's writes are charged to (ADR-0071 d1): a user key's
/// root, and a person's `<user>-review`, a session key of no root, its
/// person's root, as `oml_key_account` reads it; `<user>-curate` and
/// `<user>-admin` are charged to no account (migration 0065; the
/// operator's decision of 2026-11-19; ADR-0082 d10).
fn key_account(state: &TenantState, key_id: &Uuid) -> Option<Uuid> {
    let key = state.keys.get(key_id)?;
    if key.user.is_some() || key.credential != Credential::Session {
        return key.user;
    }
    let person = key.session_user.as_ref()?;
    let review = format!(
        "{}-{}",
        person.as_str(),
        crate::app::Capacity::Review.suffix()
    );
    if key.name.as_ref().map(|n| n.as_str()) != Some(review.as_str()) {
        return None;
    }
    state
        .workspaces
        .values()
        .find(|w| w.user_root && &w.name == person)
        .map(|w| w.workspace_id)
}

fn account_usage(
    state: &TenantState,
    root: Uuid,
    month: oml_domain::usage::Month,
) -> crate::types::UserUsage {
    let account_of = |key_id: &Uuid| key_account(state, key_id);
    let mut chains: BTreeMap<(Uuid, &str), Vec<&MemoryRecord>> = BTreeMap::new();
    for m in state.memories.values() {
        chains
            .entry((m.workspace_id, m.claim_key.as_str()))
            .or_default()
            .push(m);
    }
    let memories = chains
        .values()
        .filter(|versions| {
            let first = versions
                .iter()
                .min_by(|a, b| {
                    (a.version, a.created_at.as_str()).cmp(&(b.version, b.created_at.as_str()))
                })
                .expect("a chain has a version");
            account_of(&first.author_key_id) == Some(root)
                && versions.iter().any(|v| {
                    matches!(
                        v.status,
                        MemoryStatus::Held | MemoryStatus::Promoted | MemoryStatus::Demoted
                    )
                })
                && !versions
                    .iter()
                    .any(|v| v.status == MemoryStatus::Promoted && v.is_tip && v.retirement)
        })
        .count() as u64;
    let text_bytes = state
        .memories
        .values()
        .filter(|m| m.status != MemoryStatus::Erased && account_of(&m.author_key_id) == Some(root))
        .map(|m| m.body_bytes)
        .sum();
    let (from, until) = (month.first_day(), month.next().first_day());
    let (writes, recalls) = state
        .activity
        .iter()
        .filter(|((r, day), _)| {
            *r == root && day.as_str() >= from.as_str() && day.as_str() < until.as_str()
        })
        .fold((0, 0), |(w, r), (_, (dw, dr))| (w + dw, r + dr));
    let test_runs = state
        .test_run_meter
        .iter()
        .filter(|((r, day), _)| {
            *r == root && day.as_str() >= from.as_str() && day.as_str() < until.as_str()
        })
        .map(|(_, n)| n)
        .sum();
    let keys: Vec<Uuid> = state
        .keys
        .values()
        .filter(|k| {
            k.user == Some(root) && k.revoked_at.is_none() && k.credential != Credential::Session
        })
        .map(|k| k.key_id)
        .collect();
    let connections = state
        .connections
        .values()
        .filter(|c| c.state == ConnectionState::Open && keys.contains(&c.key_id))
        .count() as u64;
    // Every node whose name lies in the root's namespace: every node below
    // it, never the root itself (ADR-0095 d4).
    let workspaces = state
        .workspaces
        .values()
        .filter(|w| w.namespace == Some(root))
        .count() as u64;
    crate::types::UserUsage {
        memories,
        text_bytes,
        writes,
        recalls,
        keys: keys.len() as u64,
        connections,
        workspaces,
        test_runs,
    }
}

/// The ceiling a commit carries, held against the staged state: a quota
/// whose count the commit raised past its limit refuses it (ADR-0071 d3).
fn hold_ceiling(
    before: &TenantState,
    after: &TenantState,
    ceiling: &crate::ports::Ceiling,
    month: oml_domain::usage::Month,
) -> Result<(), StoreError> {
    let was = account_usage(before, ceiling.user_root, month);
    let now = account_usage(after, ceiling.user_root, month);
    for quota in oml_domain::signup::Quota::ALL {
        let limit = ceiling.quotas.get(quota);
        if now.get(quota) > was.get(quota) && now.get(quota) > limit {
            return Err(StoreError::QuotaReached(oml_domain::signup::QuotaReached {
                quota,
                limit,
                used: was.get(quota),
            }));
        }
    }
    Ok(())
}

fn append(state: &mut TenantState, req: CommitRequest) -> Result<CommitReceipt, StoreError> {
    let expected_seq = state.events.len() as u64 + 1;
    if req.event.envelope.seq != expected_seq {
        return Err(StoreError::SeqConflict {
            expected_seq,
            found_seq: req.event.envelope.seq,
        });
    }
    if let Some(last) = state.events.last()
        && req.event.envelope.prev_hash != last.hash
    {
        return Err(StoreError::PrevHashConflict { seq: expected_seq });
    }
    apply_fold(
        state,
        req.event.envelope.tenant_id,
        req.fold,
        expected_seq,
        &req.event.envelope.at,
    )?;
    if let Some(put) = req.idempotency {
        // One scope holds one record; the caller drops the staged state on
        // a refusal, so the fold above is undone with it.
        let scope = (put.scope.key_id, put.scope.workspace_id, put.scope.idem_key);
        if state.idempotency.contains_key(&scope) || state.idempotency_claims.contains_key(&scope) {
            return Err(StoreError::IdempotencyRecorded);
        }
        state.idempotency.insert(scope, put.record);
    }
    state.outbox.push(req.outbox);
    let receipt = CommitReceipt {
        seq: req.event.envelope.seq,
        hash: req.event.hash,
    };
    state.events.push(req.event);
    Ok(receipt)
}

impl Retriever for MemStore {
    /// The two keyword retrievers; this store has no BM25 statistics and no
    /// trigrams, so a composition over it serves `keyword-all` and
    /// `keyword-any` alone (ADR-0049 d7).
    fn retrievers(&self) -> Vec<RetrieverKind> {
        // The `time` leg is a predicate over declared bounds, served with
        // PostgreSQL's semantics (proposed ADR-0059 d7).
        if self.bm25_as_any_word {
            vec![
                RetrieverKind::KeywordAll,
                RetrieverKind::KeywordAny,
                RetrieverKind::Bm25,
                RetrieverKind::Bm25Postings,
                RetrieverKind::Time,
            ]
        } else {
            vec![
                RetrieverKind::KeywordAll,
                RetrieverKind::KeywordAny,
                RetrieverKind::Time,
            ]
        }
    }

    async fn retrieve(
        &self,
        tenant_id: Uuid,
        kind: RetrieverKind,
        scope: &CandidateScope,
        query: RetrievalQuery<'_>,
    ) -> Result<Retrieved, StoreError> {
        if !self.retrievers().contains(&kind) {
            return Err(StoreError::Backend(format!(
                "the in-memory store serves no {} retriever",
                kind.as_str()
            )));
        }
        let Some(tenant) = self.tenant_existing(tenant_id) else {
            return Ok(Retrieved {
                terms: words(query.query).into_iter().collect(),
                ..Retrieved::default()
            });
        };
        let state = tenant.lock().expect("tenant lock");
        // The rows of the scope's nodes alone, read by workspace, so the work
        // never depends on a row elsewhere (ADR-0072 d6).
        let mut nodes: BTreeSet<Uuid> = scope.promoted_nodes.iter().copied().collect();
        if let Some(own) = &scope.own_held {
            nodes.extend(own.nodes.iter().copied());
        }
        let rows_of = |nodes: &BTreeSet<Uuid>| -> Vec<&MemoryRecord> {
            self.rows_on(&state, nodes.iter()).collect()
        };
        let mut scoped = rows_of(&nodes);
        // The offered instructions, read by id wherever they live (ADR-0092
        // d3).
        for (id, _) in &scope.instructions {
            if let Some(m) = state.memories.get(id)
                && !nodes.contains(&m.workspace_id)
            {
                scoped.push(m);
            }
        }
        // The scope is the core's: promoted served tips on its nodes, and
        // the own held rows of its keys on theirs; the state and author
        // predicates are this read's own, never the caller's to forget
        // (ADR-0025 d4, d5, d8).
        // An offered instruction is a candidate by id, whatever its node,
        // and no other row of its kind is (ADR-0092 d3).
        let instructions = scope.instruction_candidates();
        let node_kinds = scope.node_kinds();
        let admitted = |m: &&MemoryRecord| {
            if m.retirement || !HIT_KINDS.contains(&m.kind) || !scope.kinds.contains(&m.kind) {
                return false;
            }
            // An offered row decided since the core offered it is no
            // candidate, as the store's statements read it (#497).
            let live = matches!(m.status, MemoryStatus::Promoted | MemoryStatus::Held);
            if INSTRUCTION_HIT_KINDS.contains(&m.kind) {
                return instructions.contains(&m.memory_id)
                    && live
                    && (kind == RetrieverKind::KeywordAll
                        || !scope.expired_at.is_some_and(|now| m.valid.expired_at(now)));
            }
            // A released workspace's member is a candidate by id, as the
            // store's by-id statement reads it before its own `LIMIT`,
            // whatever the claim's tip (ADR-0085 d6; B2 of 2026-11-30).
            if instructions.contains(&m.memory_id) {
                return live
                    && (kind == RetrieverKind::KeywordAll
                        || !scope.expired_at.is_some_and(|now| m.valid.expired_at(now)))
                    && scope.anchor.admits_row(m.anchor.as_deref(), m.origin_kind);
            }
            if !node_kinds.contains(&m.kind) {
                return false;
            }
            // An ended version is outside the scope unless asked for
            // (proposed ADR-0059 d3); keyword-all's v0.5.0 statement keeps
            // no such cut on PostgreSQL, and the core re-checks either way.
            if kind != RetrieverKind::KeywordAll
                && scope.expired_at.is_some_and(|now| m.valid.expired_at(now))
            {
                return false;
            }
            if !scope.anchor.admits_row(m.anchor.as_deref(), m.origin_kind) {
                return false;
            }
            // At an instant, the tips then, promoted today, and the held
            // rows recorded by then (ADR-0059 d15, d18).
            let tip = match &scope.as_of {
                None => served_tip(m),
                Some(at) => tip_at(&state, m, at),
            };
            if tip && scope.promoted_nodes.contains(&m.workspace_id) {
                return true;
            }
            if scope.as_of.as_ref().is_some_and(|at| !recorded_by(m, at)) {
                return false;
            }
            scope.own_held.as_ref().is_some_and(|own| {
                m.status == MemoryStatus::Held
                    && own.nodes.contains(&m.workspace_id)
                    && (own.author_key_ids.contains(&m.author_key_id)
                        || (own.any_author_nodes.contains(&m.workspace_id)
                            && m.scan_finding.is_none()
                            && m.scanned_under == own.current_scanner))
            })
        };
        if kind == RetrieverKind::Time {
            let Some(window) = query.window else {
                return Ok(Retrieved::default());
            };
            // Inside the window scores 1; an earlier start scores by its
            // distance to the window's start (proposed ADR-0059 d7).
            let start = window.from_us;
            let mut candidates: Vec<Candidate> = scoped
                .iter()
                .copied()
                .filter(admitted)
                .filter(|m| query.within.contains(&m.memory_id))
                .filter(|m| m.valid.overlaps(window))
                .filter_map(|m| {
                    let from = m.valid.from.as_ref()?.unix_micros();
                    #[allow(clippy::cast_precision_loss, reason = "days apart")]
                    let days = start.map_or(0, |s| (s - from).max(0)) as f64 / 86_400_000_000.0;
                    #[allow(clippy::cast_possible_truncation, reason = "a score in (0, 1]")]
                    let score = (1.0 / (1.0 + days)) as f32;
                    Some(Candidate {
                        memory_id: m.memory_id,
                        kind: m.kind,
                        ordinal: -1,
                        body_bytes: m.body_bytes,
                        score,
                        matched: Vec::new(),
                        tokens: Vec::new(),
                        more_passages: 0,
                    })
                })
                .collect();
            hit_order(&mut candidates, |c| (c.score, c.memory_id));
            candidates.truncate(query.k);
            return Ok(Retrieved {
                candidates,
                ..Retrieved::default()
            });
        }
        // A federated recall's BM25 takes its statistics over the reference
        // set's served rows alone (ADR-0072 d7).
        if let Some(reference) = &scope.reference
            && matches!(kind, RetrieverKind::Bm25 | RetrieverKind::Bm25Postings)
        {
            let r: Vec<&MemoryRecord> = rows_of(&reference.iter().copied().collect())
                .into_iter()
                .filter(|m| reference_row(m, &scope.counted_kinds, scope.expired_at))
                .collect();
            return Ok(bm25_over_reference(
                scoped.iter().copied().filter(admitted),
                &r,
                query,
            ));
        }
        let kind = if matches!(kind, RetrieverKind::Bm25 | RetrieverKind::Bm25Postings) {
            RetrieverKind::KeywordAny
        } else {
            kind
        };
        Ok(keyword_ranked(
            scoped.iter().copied().filter(admitted),
            kind,
            query,
        ))
    }

    async fn suggest(
        &self,
        _tenant_id: Uuid,
        _scope: &CandidateScope,
        _words: &[String],
        _limit: usize,
    ) -> Result<Vec<String>, StoreError> {
        Ok(Vec::new())
    }

    /// The near-copy check's candidates, keyed as migration 0027 keys them
    /// (ADR-0050 d17): each version's keys computed from its text on the
    /// read, under the same scope predicates as [`Self::retrieve`].
    async fn similar_candidates(
        &self,
        tenant_id: Uuid,
        scope: &CandidateScope,
        keys: &[i64],
        limit: usize,
    ) -> Result<Vec<Uuid>, StoreError> {
        let Some(tenant) = self.tenant_existing(tenant_id) else {
            return Ok(Vec::new());
        };
        let state = tenant.lock().expect("tenant lock");
        let mut found: Vec<(usize, Uuid)> = state
            .memories
            .values()
            .filter(|m| {
                if self.widen_similar.load(Ordering::SeqCst) {
                    return true;
                }
                if m.retirement || !SIMILAR_KINDS.contains(&m.kind) {
                    return false;
                }
                if served_tip(m) && scope.promoted_nodes.contains(&m.workspace_id) {
                    return true;
                }
                scope.own_held.as_ref().is_some_and(|own| {
                    m.status == MemoryStatus::Held
                        && own.author_key_ids.contains(&m.author_key_id)
                        && own.nodes.contains(&m.workspace_id)
                })
            })
            .filter_map(|m| {
                let shared = Fingerprint::of(m.searched())
                    .stored_keys()
                    .iter()
                    .filter(|(_, key)| keys.contains(key))
                    .count();
                (shared > 0).then_some((shared, m.memory_id))
            })
            .collect();
        found.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
        Ok(found.into_iter().take(limit).map(|(_, id)| id).collect())
    }

    async fn valid_time_counts(
        &self,
        tenant_id: Uuid,
        now_us: i64,
    ) -> Result<Option<crate::search::ValidTimeCounts>, StoreError> {
        let Some(tenant) = self.tenant_existing(tenant_id) else {
            return Ok(Some(crate::search::ValidTimeCounts::default()));
        };
        let state = tenant.lock().expect("tenant lock");
        let served = || {
            state
                .memories
                .values()
                .filter(|m| served_tip(m) && !m.retirement)
        };
        Ok(Some(crate::search::ValidTimeCounts {
            declared: served().filter(|m| m.valid.from.is_some()).count() as u64,
            expired: served().filter(|m| m.valid.expired_at(now_us)).count() as u64,
            untimed: state
                .memories
                .values()
                .filter(|m| m.status == MemoryStatus::Promoted && m.promoted_at.is_none())
                .count() as u64,
        }))
    }
}

impl JournalStore for MemStore {
    async fn web_person_reviewers(
        &self,
        tenant_id: Uuid,
    ) -> Result<Vec<PersonReviewer>, StoreError> {
        let Some(state) = self.tenant_existing(tenant_id) else {
            return Ok(Vec::new());
        };
        let state = state.lock().expect("tenant lock");
        let mut out: Vec<PersonReviewer> = state
            .keys
            .values()
            .filter(|k| {
                k.revoked_at.is_none()
                    && oml_domain::model::is_person_reviewer(
                        k.role,
                        k.used_by,
                        k.crew_id.is_some(),
                        k.profile.is_some(),
                    )
            })
            .map(|k| {
                let access = state.access.get(&k.key_id);
                PersonReviewer {
                    key: k.clone(),
                    grants: access
                        .map(|a| a.grants.iter().map(|g| g.grant.clone()).collect())
                        .unwrap_or_default(),
                    denials: access
                        .map(|a| a.denials.iter().map(|d| d.denial.clone()).collect())
                        .unwrap_or_default(),
                }
            })
            .collect();
        out.sort_by(|a, b| a.key.name.cmp(&b.key.name));
        Ok(out)
    }

    async fn upload_open(
        &self,
        session: &crate::types::UploadSession,
        per_key: u64,
        tenant_max_bytes: u64,
    ) -> Result<Result<(), oml_domain::upload::UploadRefusal>, StoreError> {
        use oml_domain::upload::UploadRefusal;
        let state = self.tenant(session.tenant_id);
        let mut state = state.lock().expect("tenant lock");
        let live = || {
            state
                .uploads
                .values()
                .map(|(s, _)| s)
                .filter(|s| s.state.counts_against_limits())
        };
        if live().filter(|s| s.key_id == session.key_id).count() as u64 >= per_key {
            return Ok(Err(UploadRefusal::SessionLimit { limit: per_key }));
        }
        if live().map(|s| s.size).sum::<u64>() + session.size > tenant_max_bytes {
            return Ok(Err(UploadRefusal::TenantLimit {
                max_bytes: tenant_max_bytes,
            }));
        }
        state
            .uploads
            .insert(session.upload_id, (session.clone(), false));
        Ok(Ok(()))
    }

    async fn upload_session(
        &self,
        tenant_id: Uuid,
        upload_id: Uuid,
    ) -> Result<Option<crate::types::UploadSession>, StoreError> {
        let Some(state) = self.tenant_existing(tenant_id) else {
            return Ok(None);
        };
        let state = state.lock().expect("tenant lock");
        Ok(state.uploads.get(&upload_id).map(|(s, _)| s.clone()))
    }

    async fn upload_part_received(
        &self,
        tenant_id: Uuid,
        upload_id: Uuid,
        n: u64,
        at: &EventTime,
        expires_at: &EventTime,
    ) -> Result<Option<crate::types::UploadSession>, StoreError> {
        let state = self.tenant(tenant_id);
        let mut state = state.lock().expect("tenant lock");
        let Some((session, _)) = state.uploads.get_mut(&upload_id) else {
            return Ok(None);
        };
        if session.state != oml_domain::upload::UploadState::Open {
            return Ok(None);
        }
        session.received.insert(n);
        session.touched_at = at.clone();
        session.expires_at = Some(expires_at.clone());
        Ok(Some(session.clone()))
    }

    async fn upload_parts_lost(
        &self,
        tenant_id: Uuid,
        upload_id: Uuid,
        parts: &[u64],
    ) -> Result<(), StoreError> {
        let state = self.tenant(tenant_id);
        let mut state = state.lock().expect("tenant lock");
        if let Some((session, _)) = state.uploads.get_mut(&upload_id)
            && session.state == oml_domain::upload::UploadState::Open
        {
            for n in parts {
                session.received.remove(n);
            }
        }
        Ok(())
    }

    async fn upload_transition(
        &self,
        tenant_id: Uuid,
        upload_id: Uuid,
        from: &[oml_domain::upload::UploadState],
        to: oml_domain::upload::UploadState,
        at: &EventTime,
        expires_at: Option<&EventTime>,
        shred: bool,
    ) -> Result<Option<crate::types::UploadSession>, StoreError> {
        use oml_domain::upload::UploadState;
        let state = self.tenant(tenant_id);
        let mut state = state.lock().expect("tenant lock");
        let Some((session, _)) = state.uploads.get_mut(&upload_id) else {
            return Ok(None);
        };
        if !from.contains(&session.state) {
            return Ok(None);
        }
        session.state = to;
        session.expires_at = expires_at.cloned();
        match to {
            UploadState::Completed => session.completed_at = Some(at.clone()),
            UploadState::Bound => session.bound_at = session.bound_at.clone().or(Some(at.clone())),
            _ => {}
        }
        if shred {
            session.part_key = None;
        }
        Ok(Some(session.clone()))
    }

    async fn uploads_expire(&self, tenant_id: Uuid, at: &EventTime) -> Result<u64, StoreError> {
        let Some(state) = self.tenant_existing(tenant_id) else {
            return Ok(0);
        };
        let mut state = state.lock().expect("tenant lock");
        let mut count = 0;
        for (session, _) in state.uploads.values_mut() {
            if session.state.counts_against_limits()
                && session
                    .expires_at
                    .as_ref()
                    .is_some_and(|e| e.unix_micros() <= at.unix_micros())
            {
                session.state = oml_domain::upload::UploadState::Expired;
                session.part_key = None;
                count += 1;
            }
        }
        Ok(count)
    }

    async fn uploads_unswept(&self, tenant_id: Uuid, limit: u32) -> Result<Vec<Uuid>, StoreError> {
        let Some(state) = self.tenant_existing(tenant_id) else {
            return Ok(Vec::new());
        };
        let state = state.lock().expect("tenant lock");
        Ok(state
            .uploads
            .iter()
            .filter(|(_, (s, removed))| s.part_key.is_none() && !removed)
            .map(|(id, _)| *id)
            .take(limit as usize)
            .collect())
    }

    async fn upload_objects_removed(
        &self,
        tenant_id: Uuid,
        upload_id: Uuid,
        _at: &EventTime,
    ) -> Result<(), StoreError> {
        let state = self.tenant(tenant_id);
        let mut state = state.lock().expect("tenant lock");
        if let Some((_, removed)) = state.uploads.get_mut(&upload_id) {
            *removed = true;
        }
        Ok(())
    }

    async fn upload_stats(
        &self,
        tenant_id: Uuid,
        stale_before: &EventTime,
    ) -> Result<crate::types::UploadStats, StoreError> {
        let mut stats = crate::types::UploadStats::default();
        let Some(state) = self.tenant_existing(tenant_id) else {
            return Ok(stats);
        };
        let state = state.lock().expect("tenant lock");
        for (session, removed) in state.uploads.values() {
            *stats
                .by_state
                .entry(session.state.as_str().to_owned())
                .or_default() += 1;
            if session.state.counts_against_limits() {
                stats.unbound_bytes += session.size;
            }
            if session.part_key.is_none() && !removed {
                stats.unswept += 1;
            }
            if session.state == oml_domain::upload::UploadState::Bound
                && session.part_key.is_some()
                && session
                    .bound_at
                    .as_ref()
                    .is_some_and(|b| b.unix_micros() < stale_before.unix_micros())
            {
                stats.staging_stale += 1;
            }
        }
        Ok(stats)
    }

    async fn import_target_view(
        &self,
        tenant_id: Uuid,
        target_workspace_id: Uuid,
        source_server_id: &str,
        source_tenant_id: &str,
        source_workspace: &str,
    ) -> Result<crate::types::ImportTargetView, StoreError> {
        let mut view = crate::types::ImportTargetView::default();
        let Some(state) = self.tenant_existing(tenant_id) else {
            return Ok(view);
        };
        let state = state.lock().expect("tenant lock");
        // The source workspace's own imports, and those from before v0.9.0,
        // which named none (the fix-round reading of 2026-12-01).
        let of_source = |i: &&crate::types::ImportRecord| {
            i.target_workspace_id == target_workspace_id
                && i.source_server_id == source_server_id
                && i.source_tenant_id == source_tenant_id
        };
        let from_source: BTreeSet<Uuid> = state
            .imports
            .values()
            .filter(of_source)
            .filter(|i| i.source_workspace == source_workspace || i.source_workspace.is_empty())
            .map(|i| i.import_id)
            .collect();
        let own: BTreeSet<Uuid> = state
            .imports
            .values()
            .filter(of_source)
            .filter(|i| i.source_workspace == source_workspace)
            .map(|i| i.import_id)
            .collect();
        let own_ids: BTreeSet<Uuid> = state
            .import_versions
            .iter()
            .filter(|(id, _)| own.contains(id))
            .map(|(_, v)| v.memory_id)
            .collect();
        let written: Vec<&crate::types::ImportedVersion> = state
            .import_versions
            .iter()
            .filter(|(id, _)| from_source.contains(id))
            .map(|(_, v)| v)
            .collect();
        let written_ids: BTreeSet<Uuid> = written.iter().map(|v| v.memory_id).collect();
        let mut tips: BTreeMap<&str, &MemoryRecord> = BTreeMap::new();
        for m in state.memories.values() {
            if m.workspace_id != target_workspace_id
                || !matches!(m.status, MemoryStatus::Held | MemoryStatus::Promoted)
            {
                continue;
            }
            let slot = tips.entry(m.claim_key.as_str()).or_insert(m);
            if m.version > slot.version {
                *slot = m;
            }
        }
        let imported_keys: BTreeSet<&str> = state
            .memories
            .values()
            .filter(|m| own_ids.contains(&m.memory_id))
            .map(|m| m.claim_key.as_str())
            .collect();
        view.tips = tips
            .into_iter()
            .map(|(key, m)| crate::types::ImportTip {
                claim_key: key.to_owned(),
                memory_id: m.memory_id,
                version: m.version,
                body_digest: m.body_digest.clone(),
                retirement: m.retirement,
                written_by_import: written_ids.contains(&m.memory_id),
                imported_from_source: imported_keys.contains(key),
            })
            .collect();
        view.imported = written
            .iter()
            .map(|v| (v.source_artifact_id.clone(), v.source_version))
            .collect();
        view.carried = written
            .iter()
            .map(|v| (v.source_artifact_id.clone(), v.memory_id))
            .collect();
        let row = |workspace: &str| {
            state
                .import_ledger
                .get(&(
                    target_workspace_id,
                    source_server_id.to_owned(),
                    source_tenant_id.to_owned(),
                    workspace.to_owned(),
                ))
                .cloned()
        };
        view.ledger = row(source_workspace).or_else(|| row("")).or_else(|| {
            state
                .import_ledger
                .iter()
                .find(|((t, server, tenant, _), _)| {
                    *t == target_workspace_id
                        && server == source_server_id
                        && tenant == source_tenant_id
                })
                .map(|(_, l)| crate::types::ImportLedgerEntry {
                    exported_at: String::new(),
                    release_label: None,
                    release_manifest_digest: None,
                    signer_fingerprint: l.signer_fingerprint.clone(),
                })
        });
        Ok(view)
    }

    async fn import_begin(
        &self,
        import: &crate::types::ImportRecord,
        at: &EventTime,
    ) -> Result<crate::types::ImportBegin, StoreError> {
        use crate::types::ImportBegin;
        use oml_domain::upload::UploadState;
        let state = self.tenant(import.tenant_id);
        let mut state = state.lock().expect("tenant lock");
        // A same-server copy binds no upload (ADR-0084 d14; C1).
        let bindable = import.upload_id.is_none_or(|upload_id| {
            state.uploads.get(&upload_id).is_some_and(|(s, _)| {
                s.state == UploadState::Completed
                    && s.key_id == import.importer_key_id
                    && s.expires_at
                        .as_ref()
                        .is_some_and(|e| e.unix_micros() > at.unix_micros())
            })
        });
        if !bindable {
            return Ok(ImportBegin::NotBindable);
        }
        // I12: the pin, inserted where none exists for the source
        // workspace, then compared with the source's pin on any of its
        // workspaces' rows (the fix-round reading of 2026-12-01).
        let ledger_key = (
            import.target_workspace_id,
            import.source_server_id.clone(),
            import.source_tenant_id.clone(),
            import.source_workspace.clone(),
        );
        let pinned = state
            .import_ledger
            .iter()
            .find(|((t, server, tenant, _), _)| {
                *t == import.target_workspace_id
                    && *server == import.source_server_id
                    && *tenant == import.source_tenant_id
            })
            .map(|(_, l)| l.signer_fingerprint.clone());
        if let Some(pinned) = &pinned
            && *pinned != import.signer_fingerprint
        {
            return Ok(ImportBegin::KeyPinned {
                pinned: pinned.clone(),
            });
        }
        state
            .import_ledger
            .entry(ledger_key)
            .or_insert_with(|| crate::types::ImportLedgerEntry {
                exported_at: String::new(),
                release_label: None,
                release_manifest_digest: None,
                signer_fingerprint: import.signer_fingerprint.clone(),
            });
        if let Some(upload_id) = import.upload_id {
            let (session, _) = state
                .uploads
                .get_mut(&upload_id)
                .expect("checked bindable above");
            session.state = UploadState::Bound;
            session.expires_at = None;
            session.bound_at = Some(at.clone());
        }
        state.imports.insert(import.import_id, import.clone());
        Ok(ImportBegin::Begun)
    }

    async fn imports_end_stopped(
        &self,
        tenant_id: Uuid,
        started_before: &EventTime,
        at: &EventTime,
        live: &[Uuid],
    ) -> Result<u64, StoreError> {
        let Some(state) = self.tenant_existing(tenant_id) else {
            return Ok(0);
        };
        let mut state = state.lock().expect("tenant lock");
        let mut uploads = Vec::new();
        for import in state.imports.values_mut() {
            if import.state == oml_domain::import::ImportState::Running
                && import.created_at.unix_micros() < started_before.unix_micros()
                && !live.contains(&import.import_id)
            {
                import.state = oml_domain::import::ImportState::Failed;
                import.ended_at = Some(at.clone());
                // A copy's row has no upload, and counts as stopped all
                // the same.
                uploads.push(import.upload_id);
            }
        }
        // Every bound upload whose import is not running loses its key: the
        // stopped ones above, and any whose end could not shred it.
        let ended: Vec<Uuid> = state
            .imports
            .values()
            .filter(|i| i.state != oml_domain::import::ImportState::Running)
            .filter_map(|i| i.upload_id)
            .collect();
        for id in &ended {
            if let Some((session, _)) = state.uploads.get_mut(id)
                && session.state == oml_domain::upload::UploadState::Bound
            {
                session.part_key = None;
            }
        }
        Ok(uploads.len() as u64)
    }

    async fn flagged_creates(&self, tenant_id: Uuid) -> Result<Vec<(Uuid, u64)>, StoreError> {
        let Some(state) = self.tenant_existing(tenant_id) else {
            return Ok(Vec::new());
        };
        let state = state.lock().expect("tenant lock");
        let mut counts: BTreeMap<Uuid, u64> = BTreeMap::new();
        for event in &state.events {
            let envelope = &event.envelope;
            if envelope.event_type == oml_domain::envelope::event_types::WORKSPACE_CREATE
                && envelope.payload.get("create_grant_id").is_some()
                && let Some(key_id) = envelope.api_key_id
            {
                *counts.entry(key_id).or_default() += 1;
            }
        }
        Ok(counts.into_iter().collect())
    }

    async fn workspace_creator_if_empty(
        &self,
        tenant_id: Uuid,
        workspace_id: Uuid,
    ) -> Result<Option<Uuid>, StoreError> {
        let Some(state) = self.tenant_existing(tenant_id) else {
            return Ok(None);
        };
        let state = state.lock().expect("tenant lock");
        let holds = state
            .by_workspace
            .get(&workspace_id)
            .is_some_and(|ids| !ids.is_empty())
            || state
                .workspaces
                .values()
                .any(|w| w.parent_id == Some(workspace_id));
        if holds {
            return Ok(None);
        }
        let id = workspace_id.to_string();
        Ok(state
            .events
            .iter()
            .find(|e| {
                e.envelope.event_type == oml_domain::envelope::event_types::WORKSPACE_CREATE
                    && e.envelope
                        .payload
                        .get("workspace_id")
                        .and_then(Value::as_str)
                        == Some(id.as_str())
            })
            .and_then(|e| e.envelope.api_key_id))
    }

    async fn import_version_recorded(
        &self,
        tenant_id: Uuid,
        import_id: Uuid,
        version: &crate::types::ImportedVersion,
    ) -> Result<(), StoreError> {
        let state = self.tenant(tenant_id);
        let mut state = state.lock().expect("tenant lock");
        if !state.imports.contains_key(&import_id) {
            return Err(StoreError::Backend(format!(
                "import {import_id} is not held"
            )));
        }
        if !state
            .import_versions
            .iter()
            .any(|(id, v)| *id == import_id && v.memory_id == version.memory_id)
        {
            state.import_versions.push((import_id, version.clone()));
        }
        state
            .import_provenance
            .insert(version.memory_id, version.provenance.clone());
        Ok(())
    }

    async fn import_members(
        &self,
        tenant_id: Uuid,
        import_id: Uuid,
    ) -> Result<Vec<crate::types::ImportedVersion>, StoreError> {
        Ok(self
            .tenant_existing(tenant_id)
            .map(|state| {
                state
                    .lock()
                    .expect("tenant lock")
                    .import_versions
                    .iter()
                    .filter(|(id, _)| *id == import_id)
                    .map(|(_, v)| crate::types::ImportedVersion {
                        provenance: Value::Null,
                        ..v.clone()
                    })
                    .collect()
            })
            .unwrap_or_default())
    }

    async fn import_provenance(
        &self,
        tenant_id: Uuid,
        memory_id: Uuid,
    ) -> Result<Option<Value>, StoreError> {
        Ok(self.tenant_existing(tenant_id).and_then(|state| {
            state
                .lock()
                .expect("tenant lock")
                .import_provenance
                .get(&memory_id)
                .cloned()
        }))
    }

    async fn promoted_tip_ids(
        &self,
        tenant_id: Uuid,
        nodes: &[Uuid],
    ) -> Result<Vec<Uuid>, StoreError> {
        Ok(self
            .tenant_existing(tenant_id)
            .map(|state| {
                let state = state.lock().expect("tenant lock");
                state
                    .memories
                    .values()
                    .filter(|m| {
                        nodes.contains(&m.workspace_id)
                            && m.status == MemoryStatus::Promoted
                            && m.is_tip
                            && !m.retirement
                    })
                    .map(|m| m.memory_id)
                    .collect()
            })
            .unwrap_or_default())
    }

    async fn import_provenances(
        &self,
        tenant_id: Uuid,
        memory_ids: &[Uuid],
    ) -> Result<Vec<(Uuid, Value)>, StoreError> {
        Ok(self
            .tenant_existing(tenant_id)
            .map(|state| {
                let state = state.lock().expect("tenant lock");
                memory_ids
                    .iter()
                    .filter_map(|id| state.import_provenance.get(id).map(|v| (*id, v.clone())))
                    .collect()
            })
            .unwrap_or_default())
    }

    async fn import_failed(
        &self,
        tenant_id: Uuid,
        import_id: Uuid,
        at: &EventTime,
        counts: &BTreeMap<String, u64>,
        refusals: &[crate::types::ImportRefusal],
    ) -> Result<(), StoreError> {
        let state = self.tenant(tenant_id);
        let mut state = state.lock().expect("tenant lock");
        if let Some(import) = state.imports.get_mut(&import_id)
            && import.state == oml_domain::import::ImportState::Running
        {
            import.state = oml_domain::import::ImportState::Failed;
            import.ended_at = Some(at.clone());
            import.counts = counts.clone();
            import.refusals = refusals.to_vec();
        }
        Ok(())
    }

    async fn import_record(
        &self,
        tenant_id: Uuid,
        import_id: Uuid,
    ) -> Result<Option<crate::types::ImportRecord>, StoreError> {
        let Some(state) = self.tenant_existing(tenant_id) else {
            return Ok(None);
        };
        let state = state.lock().expect("tenant lock");
        Ok(state.imports.get(&import_id).map(|import| {
            let mut import = import.clone();
            import.position = state
                .import_versions
                .iter()
                .filter(|(id, _)| *id == import_id)
                .count() as u64;
            import
        }))
    }

    async fn imports_of_keys(
        &self,
        tenant_id: Uuid,
        key_ids: &[Uuid],
        state_named: Option<oml_domain::import::ImportState>,
        before: Option<(&EventTime, Uuid)>,
        limit: usize,
    ) -> Result<Vec<crate::types::ImportRecord>, StoreError> {
        Ok(self.imports_where(tenant_id, before, limit, |i| {
            key_ids.contains(&i.importer_key_id) && state_named.is_none_or(|s| i.state == s)
        }))
    }

    async fn ended_imports(
        &self,
        tenant_id: Uuid,
        workspace: Option<Uuid>,
        before: Option<(&EventTime, Uuid)>,
        limit: usize,
    ) -> Result<Vec<crate::types::ImportRecord>, StoreError> {
        Ok(self.imports_where(tenant_id, before, limit, |i| {
            i.state != oml_domain::import::ImportState::Running
                && workspace.is_none_or(|w| i.target_workspace_id == w)
        }))
    }

    async fn import_stats(
        &self,
        tenant_id: Uuid,
        stopped_before: &EventTime,
    ) -> Result<crate::types::ImportStats, StoreError> {
        let mut stats = crate::types::ImportStats::default();
        let Some(state) = self.tenant_existing(tenant_id) else {
            return Ok(stats);
        };
        let state = state.lock().expect("tenant lock");
        for import in state.imports.values() {
            *stats
                .by_state
                .entry(import.state.as_str().to_owned())
                .or_default() += 1;
            stats.allow_older += u64::from(import.allow_older);
            if import.state == oml_domain::import::ImportState::Running
                && import.created_at.unix_micros() < stopped_before.unix_micros()
            {
                stats.stopped += 1;
            }
        }
        // I14: an import's idempotency record naming a version with no
        // provenance.
        stats.unprovenanced = state
            .idempotency
            .iter()
            .filter(|((_, _, idem), _)| idem.starts_with("import:"))
            .filter_map(|(_, record)| record.response.get("memory_id")?.as_str()?.parse().ok())
            .filter(|id: &Uuid| !state.import_provenance.contains_key(id))
            .count() as u64;
        stats.erasure_notices = state
            .notices
            .iter()
            .filter(|n| {
                n.kind == oml_domain::notice::NoticeKind::ImportErasure && n.dismissed_at.is_none()
            })
            .map(|n| n.notice_id)
            .collect::<BTreeSet<_>>()
            .len() as u64;
        Ok(stats)
    }

    async fn export_policy(
        &self,
        tenant_id: Uuid,
    ) -> Result<oml_domain::export::ExportPolicy, StoreError> {
        Ok(self
            .tenant_existing(tenant_id)
            .map(|s| s.lock().expect("tenant lock").export_policy)
            .unwrap_or_default())
    }

    async fn export_allowed(
        &self,
        tenant_id: Uuid,
        workspace_id: Uuid,
        at: &EventTime,
    ) -> Result<bool, StoreError> {
        let Some(state) = self.tenant_existing(tenant_id) else {
            return Ok(false);
        };
        let state = state.lock().expect("tenant lock");
        Ok(state.export_allowances.get(&workspace_id).is_some_and(|a| {
            a.until
                .as_ref()
                .is_none_or(|u| u.unix_micros() > at.unix_micros())
        }))
    }

    async fn export_allowances(
        &self,
        tenant_id: Uuid,
    ) -> Result<Vec<crate::types::ExportAllowance>, StoreError> {
        Ok(self
            .tenant_existing(tenant_id)
            .map(|s| {
                s.lock()
                    .expect("tenant lock")
                    .export_allowances
                    .values()
                    .cloned()
                    .collect()
            })
            .unwrap_or_default())
    }

    async fn export_versions(
        &self,
        tenant_id: Uuid,
        nodes: &[Uuid],
        own_keys: &[Uuid],
    ) -> Result<Vec<MemoryRecord>, StoreError> {
        let Some(state) = self.tenant_existing(tenant_id) else {
            return Ok(Vec::new());
        };
        let state = state.lock().expect("tenant lock");
        let mut rows: Vec<MemoryRecord> = state
            .memories
            .values()
            .filter(|m| nodes.contains(&m.workspace_id))
            .filter(|m| {
                m.status == MemoryStatus::Promoted
                    || (m.status == MemoryStatus::Erased && m.promoted_at.is_some())
                    || own_keys.contains(&m.author_key_id)
            })
            .cloned()
            .collect();
        rows.sort_by_key(|m| (m.created_at.unix_micros(), m.memory_id));
        Ok(rows)
    }

    async fn export_body_bytes(
        &self,
        tenant_id: Uuid,
        nodes: &[Uuid],
        own_keys: &[Uuid],
    ) -> Result<u64, StoreError> {
        let Some(state) = self.tenant_existing(tenant_id) else {
            return Ok(0);
        };
        let state = state.lock().expect("tenant lock");
        Ok(state
            .memories
            .values()
            .filter(|m| nodes.contains(&m.workspace_id) && m.status != MemoryStatus::Erased)
            .filter(|m| m.status == MemoryStatus::Promoted || own_keys.contains(&m.author_key_id))
            .map(|m| m.body_bytes)
            .sum())
    }

    async fn exported_bytes(
        &self,
        tenant_id: Uuid,
        user_root: Uuid,
        at: &EventTime,
    ) -> Result<u64, StoreError> {
        let Some(state) = self.tenant_existing(tenant_id) else {
            return Ok(0);
        };
        let state = state.lock().expect("tenant lock");
        let month = oml_domain::usage::Month::of(at);
        let (from, until) = (month.first_day(), month.next().first_day());
        Ok(state
            .exports
            .iter()
            .filter(|((r, day), _)| {
                *r == user_root && day.as_str() >= from.as_str() && day.as_str() < until.as_str()
            })
            .map(|(_, b)| b)
            .sum())
    }

    async fn tenant_exported_bytes(
        &self,
        tenant_id: Uuid,
        at: &EventTime,
    ) -> Result<u64, StoreError> {
        let Some(state) = self.tenant_existing(tenant_id) else {
            return Ok(0);
        };
        let state = state.lock().expect("tenant lock");
        let month = oml_domain::usage::Month::of(at);
        let (from, until) = (month.first_day(), month.next().first_day());
        Ok(state
            .tenant_exports
            .iter()
            .filter(|(day, _)| day.as_str() >= from.as_str() && day.as_str() < until.as_str())
            .map(|(_, b)| b)
            .sum())
    }

    async fn user_usage(
        &self,
        tenant_id: Uuid,
        user_root: Uuid,
        at: &EventTime,
    ) -> Result<crate::types::UserUsage, StoreError> {
        let Some(state) = self.tenant_existing(tenant_id) else {
            return Ok(crate::types::UserUsage::default());
        };
        let state = state.lock().expect("tenant lock");
        Ok(account_usage(
            &state,
            user_root,
            oml_domain::usage::Month::of(at),
        ))
    }

    async fn account_profile(
        &self,
        tenant_id: Uuid,
        user_root: Uuid,
    ) -> Result<Option<String>, StoreError> {
        self.account_profile_reads.fetch_add(1, Ordering::SeqCst);
        Ok(self.tenant_existing(tenant_id).and_then(|state| {
            state
                .lock()
                .expect("tenant lock")
                .account_profiles
                .get(&user_root)
                .cloned()
        }))
    }

    async fn meter_recalls(
        &self,
        tenant_id: Uuid,
        user_root: Uuid,
        day: &str,
        count: u64,
    ) -> Result<(), StoreError> {
        let state = self.tenant(tenant_id);
        let mut state = state.lock().expect("tenant lock");
        state
            .activity
            .entry((user_root, day.to_owned()))
            .or_default()
            .1 += count;
        Ok(())
    }

    async fn usage_accounts(
        &self,
        tenant_id: Uuid,
        month: oml_domain::usage::Month,
    ) -> Result<Vec<crate::types::AccountCounters>, StoreError> {
        let Some(state) = self.tenant_existing(tenant_id) else {
            return Ok(Vec::new());
        };
        let state = state.lock().expect("tenant lock");
        let roots: std::collections::BTreeSet<Uuid> = state
            .keys
            .values()
            .filter_map(|k| k.user)
            .chain(state.activity.keys().map(|(r, _)| *r))
            .collect();
        Ok(roots
            .into_iter()
            .map(|root| crate::types::AccountCounters {
                user_root: root,
                profile: state.account_profiles.get(&root).cloned(),
                usage: account_usage(&state, root, month),
            })
            .collect())
    }

    /// The double rolls nothing up: its ledger is empty.
    async fn usage_ledger(
        &self,
        _tenant_id: Uuid,
        _month: oml_domain::usage::Month,
    ) -> Result<Vec<crate::types::LedgerRow>, StoreError> {
        Ok(Vec::new())
    }

    /// The double reads its meters from the rows, so nothing drifts.
    async fn usage_drift(
        &self,
        _tenant_id: Uuid,
        _month: oml_domain::usage::Month,
    ) -> Result<Vec<crate::types::MeterDrift>, StoreError> {
        Ok(Vec::new())
    }

    async fn user_quota_overrides(
        &self,
        tenant_id: Uuid,
        user_root: Uuid,
    ) -> Result<Vec<(oml_domain::signup::Quota, u64)>, StoreError> {
        let Some(state) = self.tenant_existing(tenant_id) else {
            return Ok(Vec::new());
        };
        let state = state.lock().expect("tenant lock");
        Ok(state
            .user_quotas
            .get(&user_root)
            .map(|o| o.iter().map(|(q, l)| (*q, *l)).collect())
            .unwrap_or_default())
    }

    async fn commit_chain(&self, reqs: Vec<CommitRequest>) -> Result<CommitReceipt, StoreError> {
        {
            let mut refuse = self.refuse_next.lock().expect("refusal lock");
            if refuse
                .as_ref()
                .is_some_and(|(t, _)| reqs.iter().any(|r| r.event.envelope.event_type == *t))
                && let Some((_, error)) = refuse.take()
            {
                return Err(error);
            }
        }
        // A held memory's row needs its tenant's partition (ADR-0034 d11).
        if let Some(req) = reqs.iter().find(|r| {
            matches!(r.fold, MetadataFold::MemoryHeld { .. })
                && !self
                    .partitions
                    .lock()
                    .expect("partitions lock")
                    .contains(&r.event.envelope.tenant_id)
        }) {
            return Err(StoreError::Backend(format!(
                "no partition of memories holds tenant {}",
                req.event.envelope.tenant_id
            )));
        }
        // The deployment's tenant names, which a genesis and a naming give.
        let tenant_names: Vec<(bool, Name)> = reqs
            .iter()
            .filter_map(|r| match &r.fold {
                MetadataFold::TenantGenesis { name } => Some((true, name.clone())),
                MetadataFold::NamesAssigned(naming) => naming
                    .names
                    .iter()
                    .find(|a| a.kind == NamedKind::Tenant)
                    .map(|a| (false, a.name.clone())),
                _ => None,
            })
            .collect();
        let mut reqs = reqs.into_iter();
        let Some(first) = reqs.next() else {
            return Err(StoreError::Backend(
                "an empty chain commits nothing".to_owned(),
            ));
        };
        let tenant_id = first.event.envelope.tenant_id;
        let tenant = self.tenant(tenant_id);
        // The per-tenant lock IS the serialization point the real adapter
        // provides with a row lock on the chain head (ADR-0002). The links
        // apply to a copy that replaces the state only once every one has
        // applied, so a refused link leaves the earlier ones unwritten.
        let receipt = {
            let mut state = tenant.lock().expect("tenant lock");
            let mut staged = state.clone();
            // A held version's write is the month's of its own clock read,
            // as its row is (ADR-0071 d2).
            let month = oml_domain::usage::Month::of(match &first.fold {
                MetadataFold::MemoryHeld { memory, .. } => &memory.created_at,
                _ => &first.event.envelope.at,
            });
            let mut ceilings: Vec<crate::ports::Ceiling> = first.ceiling.into_iter().collect();
            let mut receipt = append(&mut staged, first)?;
            for req in reqs {
                if req.event.envelope.tenant_id != tenant_id {
                    return Err(StoreError::Backend(
                        "a chain commit names one tenant".to_owned(),
                    ));
                }
                ceilings.extend(req.ceiling);
                receipt = append(&mut staged, req)?;
            }
            for ceiling in &ceilings {
                hold_ceiling(&state, &staged, ceiling, month)?;
            }
            if !tenant_names.is_empty() {
                let mut names = self.tenant_names.lock().expect("tenant names lock");
                let mut staged_names = names.clone();
                for (genesis, name) in &tenant_names {
                    if *genesis {
                        name_tenant(&mut staged_names, tenant_id, name)?;
                    } else {
                        assign_tenant_name(&mut staged_names, tenant_id, name)?;
                    }
                }
                *names = staged_names;
            }
            *state = staged;
            receipt
        };
        self.after_commit().await;
        Ok(receipt)
    }

    async fn create_tenant_partitions(&self, tenant_id: Uuid) -> Result<(), StoreError> {
        if let Some(error) = self
            .refuse_partition
            .lock()
            .expect("partition refusal lock")
            .take()
        {
            return Err(error);
        }
        let mut partitions = self.partitions.lock().expect("partitions lock");
        if partitions.contains(&tenant_id) {
            // The relation exists already, as CREATE TABLE refuses it.
            return Err(StoreError::Partition(format!(
                "tenant {tenant_id} already has its partition"
            )));
        }
        partitions.push(tenant_id);
        Ok(())
    }

    async fn chain_head(&self, tenant_id: Uuid) -> Result<Option<ChainHead>, StoreError> {
        let interleaved = self
            .before_head_read
            .lock()
            .expect("interleave lock")
            .take();
        if let Some(Interleaved(work)) = interleaved {
            work.await;
        }
        let armed = self
            .before_next_head
            .lock()
            .expect("interleave lock")
            .take();
        if let Some(HeadInterleave(build)) = armed {
            let head = self
                .tenant_existing(tenant_id)
                .and_then(|t| t.lock().expect("tenant lock").events.last().cloned());
            self.commit_chain(vec![build(head.as_ref())]).await?;
        }
        let Some(tenant) = self.tenant_existing(tenant_id) else {
            return Ok(None);
        };
        let state = tenant.lock().expect("tenant lock");
        Ok(state.events.last().map(|e| ChainHead {
            tenant_id,
            seq: e.envelope.seq,
            hash: e.hash,
        }))
    }

    async fn events_range(
        &self,
        tenant_id: Uuid,
        from_seq: u64,
        limit: usize,
    ) -> Result<Vec<crate::domain::SignedEnvelope>, StoreError> {
        let Some(tenant) = self.tenant_existing(tenant_id) else {
            return Ok(Vec::new());
        };
        let state = tenant.lock().expect("tenant lock");
        Ok(state
            .events
            .iter()
            .filter(|e| e.envelope.seq >= from_seq)
            .take(limit)
            .cloned()
            .collect())
    }

    async fn events_with_subjects(
        &self,
        tenant_id: Uuid,
        from_seq: u64,
        limit: usize,
    ) -> Result<TailScan, StoreError> {
        let Some(tenant) = self.tenant_existing(tenant_id) else {
            return Ok(TailScan::default());
        };
        // One lock is one snapshot: the head and the scan agree.
        let state = tenant.lock().expect("tenant lock");
        let events = state
            .events
            .iter()
            .filter(|e| e.envelope.seq >= from_seq)
            .take(limit)
            .map(|e| TailEvent {
                subject: claim_subject(&e.envelope.event_type, &e.envelope.payload)
                    .and_then(|id| state.memories.get(&id))
                    .map(|m| SubjectRow {
                        artifact_id: m.memory_id,
                        workspace_id: m.workspace_id,
                        author_key_id: m.author_key_id,
                    }),
                event: e.clone(),
            })
            .collect();
        Ok(TailScan {
            head_seq: state.events.last().map_or(0, |e| e.envelope.seq),
            events,
        })
    }

    async fn memory(
        &self,
        tenant_id: Uuid,
        memory_id: Uuid,
    ) -> Result<Option<MemoryRecord>, StoreError> {
        let Some(tenant) = self.tenant_existing(tenant_id) else {
            return Ok(None);
        };
        let mut state = tenant.lock().expect("tenant lock");
        if self
            .promote_on_next_memory_read
            .swap(false, Ordering::SeqCst)
            && let Some(m) = state.memories.get_mut(&memory_id)
            && m.status == MemoryStatus::Held
        {
            m.status = MemoryStatus::Promoted;
            m.is_tip = true;
        }
        Ok(state.memories.get(&memory_id).cloned())
    }

    async fn memories(
        &self,
        tenant_id: Uuid,
        memory_ids: &[Uuid],
    ) -> Result<Vec<MemoryRecord>, StoreError> {
        let Some(tenant) = self.tenant_existing(tenant_id) else {
            return Ok(Vec::new());
        };
        let state = tenant.lock().expect("tenant lock");
        Ok(memory_ids
            .iter()
            .filter_map(|id| state.memories.get(id).cloned())
            .collect())
    }

    async fn tenant_search_default(&self, tenant_id: Uuid) -> Result<Option<String>, StoreError> {
        Ok(self
            .tenant_existing(tenant_id)
            .and_then(|t| t.lock().expect("tenant lock").search_default.clone()))
    }

    async fn tenant_query_text_since(
        &self,
        tenant_id: Uuid,
    ) -> Result<Option<EventTime>, StoreError> {
        Ok(self
            .tenant_existing(tenant_id)
            .and_then(|t| t.lock().expect("tenant lock").query_text_since.clone()))
    }

    /// One read of the tenant's row: the default pipeline and the policy,
    /// which counts as no federation read, as the PostgreSQL store reads
    /// both off the row it reads for the pipeline.
    async fn recall_defaults(
        &self,
        tenant_id: Uuid,
    ) -> Result<(Option<String>, crate::federation::FederationPolicy), StoreError> {
        Ok(self
            .tenant_existing(tenant_id)
            .map(|t| {
                let state = t.lock().expect("tenant lock");
                (state.search_default.clone(), state.federation)
            })
            .unwrap_or_default())
    }

    async fn federation_policy(
        &self,
        tenant_id: Uuid,
    ) -> Result<crate::federation::FederationPolicy, StoreError> {
        self.federation_reads.fetch_add(1, Ordering::SeqCst);
        Ok(self
            .tenant_existing(tenant_id)
            .map(|t| t.lock().expect("tenant lock").federation)
            .unwrap_or_default())
    }

    async fn federation_declining(
        &self,
        tenant_id: Uuid,
        nodes: &[Uuid],
    ) -> Result<Vec<Uuid>, StoreError> {
        self.federation_reads.fetch_add(1, Ordering::SeqCst);
        let Some(tenant) = self.tenant_existing(tenant_id) else {
            return Ok(Vec::new());
        };
        let state = tenant.lock().expect("tenant lock");
        let mut declining: Vec<Uuid> = nodes
            .iter()
            .filter(|n| state.declining.contains(n))
            .copied()
            .collect();
        declining.sort_unstable();
        declining.dedup();
        Ok(declining)
    }

    /// The reference set's counts over this store's words (ADR-0072 d4.2):
    /// per node, its served unexpired versions of the kinds and how many
    /// hold each query word. This store prunes nothing.
    async fn reference_counts(
        &self,
        tenant_id: Uuid,
        scope: &crate::federation::CountsScope,
        query: &str,
    ) -> Result<crate::federation::ReferenceCounts, StoreError> {
        self.federation_reads.fetch_add(1, Ordering::SeqCst);
        let words: Vec<String> = words(query).into_iter().collect();
        let mut nodes: BTreeMap<Uuid, oml_domain::federation::SourceCounts> = scope
            .nodes
            .iter()
            .map(|n| {
                (
                    *n,
                    oml_domain::federation::SourceCounts {
                        rows: 0,
                        df: vec![0; words.len()],
                    },
                )
            })
            .collect();
        if let Some(tenant) = self.tenant_existing(tenant_id) {
            let state = tenant.lock().expect("tenant lock");
            let rows = self.rows_on(&state, scope.nodes.iter());
            for m in rows {
                if !reference_row(m, &scope.kinds, scope.expired_at) {
                    continue;
                }
                let Some(counts) = nodes.get_mut(&m.workspace_id) else {
                    continue;
                };
                counts.rows += 1;
                let body = self::words(&m.body);
                for (i, w) in words.iter().enumerate() {
                    if body.contains(w) {
                        counts.df[i] += 1;
                    }
                }
            }
        }
        Ok(crate::federation::ReferenceCounts {
            words,
            pruned: Vec::new(),
            nodes,
        })
    }

    /// Every word's counts over the nodes, as [`Self::reference_counts`]
    /// counts a query's words: a federation read, made off the request path.
    async fn vocabulary_counts(
        &self,
        tenant_id: Uuid,
        scope: &crate::federation::CountsScope,
        max_pairs: usize,
    ) -> Result<Option<crate::federation::VocabularyCounts>, StoreError> {
        self.federation_reads.fetch_add(1, Ordering::SeqCst);
        if self.pause_vocabulary.swap(false, Ordering::SeqCst) {
            YieldOnce(false).await;
        }
        if self.hang_vocabulary.swap(false, Ordering::SeqCst) {
            std::future::pending::<()>().await;
        }
        let mut rows: BTreeMap<Uuid, u64> = scope.nodes.iter().map(|n| (*n, 0)).collect();
        let mut df: BTreeMap<(Uuid, i64), u64> = BTreeMap::new();
        if let Some(tenant) = self.tenant_existing(tenant_id) {
            let state = tenant.lock().expect("tenant lock");
            let held = self.rows_on(&state, scope.nodes.iter());
            for m in held {
                if !reference_row(m, &scope.kinds, scope.expired_at) {
                    continue;
                }
                let Some(n) = rows.get_mut(&m.workspace_id) else {
                    continue;
                };
                *n += 1;
                for w in words(&m.body) {
                    *df.entry((m.workspace_id, form_key(&w))).or_default() += 1;
                }
                if df.len() > max_pairs {
                    return Ok(None);
                }
            }
        }
        Ok(Some(crate::federation::VocabularyCounts::from_counts(
            rows,
            df.into_iter().map(|((node, form), n)| (node, form, n)),
        )))
    }

    /// The query's words looked up in the vocabulary: one signal read, no
    /// count read. This store prunes nothing.
    async fn counts_from_vocabulary(
        &self,
        vocabulary: &crate::federation::VocabularyCounts,
        query: &str,
        _prunes: bool,
    ) -> Result<crate::federation::ReferenceCounts, StoreError> {
        self.widen_signal_reads.fetch_add(1, Ordering::SeqCst);
        let words: Vec<String> = words(query).into_iter().collect();
        let keys: Vec<i64> = words.iter().map(|w| form_key(w)).collect();
        let nodes = vocabulary
            .rows
            .iter()
            .map(|(node, n)| {
                (
                    *node,
                    oml_domain::federation::SourceCounts {
                        rows: *n,
                        df: keys.iter().map(|k| vocabulary.df(node, *k)).collect(),
                    },
                )
            })
            .collect();
        Ok(crate::federation::ReferenceCounts {
            words,
            pruned: Vec::new(),
            nodes,
        })
    }

    async fn steering_in_force(
        &self,
        tenant_id: Uuid,
        nodes: &[Uuid],
    ) -> Result<Vec<MemoryRecord>, StoreError> {
        let Some(tenant) = self.tenant_existing(tenant_id) else {
            return Ok(Vec::new());
        };
        let state = tenant.lock().expect("tenant lock");
        // A promoted version always carries the `promoted_at` its fold
        // stamped, so no row in force is passed over here.
        // The named nodes' rows alone, read by workspace.
        let mut rows: Vec<(u32, EventTime, MemoryRecord)> = self
            .rows_on(&state, nodes.iter())
            .filter(|m| served_tip(m) && m.kind == MemoryKind::Steering)
            .filter_map(|m| {
                let depth = nodes.iter().position(|n| *n == m.workspace_id)?;
                Some((
                    u32::try_from(depth).unwrap_or(u32::MAX),
                    m.promoted_at.clone()?,
                    m.clone(),
                ))
            })
            .collect();
        steering_order(&mut rows, |(depth, at, m)| (*depth, at, m.memory_id));
        Ok(rows.into_iter().map(|(_, _, m)| m).collect())
    }

    async fn steering_as_of(
        &self,
        tenant_id: Uuid,
        nodes: &[Uuid],
        as_of: &EventTime,
    ) -> Result<Vec<MemoryRecord>, StoreError> {
        let Some(tenant) = self.tenant_existing(tenant_id) else {
            return Ok(Vec::new());
        };
        let state = tenant.lock().expect("tenant lock");
        let mut rows: Vec<(u32, EventTime, MemoryRecord)> = self
            .rows_on(&state, nodes.iter())
            .filter(|m| m.kind == MemoryKind::Steering && !m.retirement && tip_at(&state, m, as_of))
            .filter_map(|m| {
                let depth = nodes.iter().position(|n| *n == m.workspace_id)?;
                Some((
                    u32::try_from(depth).unwrap_or(u32::MAX),
                    m.promoted_at.clone()?,
                    m.clone(),
                ))
            })
            .collect();
        steering_order(&mut rows, |(depth, at, m)| (*depth, at, m.memory_id));
        Ok(rows.into_iter().map(|(_, _, m)| m).collect())
    }

    async fn tips_as_of(
        &self,
        tenant_id: Uuid,
        memory_ids: &[Uuid],
        as_of: &EventTime,
    ) -> Result<Vec<Uuid>, StoreError> {
        let Some(tenant) = self.tenant_existing(tenant_id) else {
            return Ok(Vec::new());
        };
        let state = tenant.lock().expect("tenant lock");
        Ok(memory_ids
            .iter()
            .filter(|id| {
                state
                    .memories
                    .get(id)
                    .is_some_and(|m| tip_at(&state, m, as_of))
            })
            .copied()
            .collect())
    }

    async fn instruction_rows(
        &self,
        tenant_id: Uuid,
        kind: MemoryKind,
        nodes: &[Uuid],
        author_key_id: Uuid,
        held_nodes: &[Uuid],
        bodies: bool,
    ) -> Result<Vec<MemoryRecord>, StoreError> {
        if self.fail_instruction_rows.load(Ordering::SeqCst) {
            return Err(StoreError::Backend(
                "the connection was lost before the instruction rows were read".to_owned(),
            ));
        }
        let Some(tenant) = self.tenant_existing(tenant_id) else {
            return Ok(Vec::new());
        };
        let state = tenant.lock().expect("tenant lock");
        Ok(state
            .memories
            .values()
            .filter(|m| m.kind == kind && nodes.contains(&m.workspace_id))
            .filter(|m| {
                served_tip(m)
                    || (m.status == MemoryStatus::Held
                        && (m.author_key_id == author_key_id
                            || held_nodes.contains(&m.workspace_id)))
            })
            .map(|m| {
                let mut m = m.clone();
                if !bodies {
                    m.body = String::new();
                    // The search text carries a titled version's body.
                    m.format.search_text = None;
                }
                m
            })
            .collect())
    }

    async fn list_memories(
        &self,
        tenant_id: Uuid,
        filter: &ListingFilter,
        after: Option<&ListingPosition>,
        limit: usize,
    ) -> Result<Vec<MemoryRecord>, StoreError> {
        let Some(tenant) = self.tenant_existing(tenant_id) else {
            return Ok(Vec::new());
        };
        let state = tenant.lock().expect("tenant lock");
        let in_scope = |m: &MemoryRecord| match &filter.scope {
            ListingScope::Own { key_ids, masked } => {
                key_ids.contains(&m.author_key_id) && !masked.contains(&m.workspace_id)
            }
            ListingScope::Tips {
                nodes,
                held,
                current_scanner,
                members,
            } => {
                // A released workspace's members by id (ADR-0085 d6; B2).
                (members.contains(&m.memory_id)
                    && m.status == MemoryStatus::Promoted
                    && !m.retirement)
                    || nodes.contains(&m.workspace_id)
                        && (match &filter.as_of {
                            None => m.status == MemoryStatus::Promoted && m.is_tip,
                            Some(at) => tip_at(&state, m, at),
                        } || (held.contains(&m.workspace_id)
                            && filter.as_of.as_ref().is_none_or(|at| recorded_by(m, at))
                            && m.status == MemoryStatus::Held
                            && !m.retirement
                            && m.scan_finding.is_none()
                            && &m.scanned_under == current_scanner))
            }
        };
        let position = |m: &MemoryRecord| (m.created_at.as_str().to_owned(), m.memory_id);
        let mut rows: Vec<MemoryRecord> = state
            .memories
            .values()
            .filter(|m| in_scope(m))
            .filter(|m| {
                filter
                    .subtree
                    .as_ref()
                    .is_none_or(|nodes| nodes.contains(&m.workspace_id))
            })
            .filter(|m| filter.states.is_empty() || filter.states.iter().any(|c| c.admits(m)))
            .filter(|m| filter.kinds.is_empty() || filter.kinds.contains(&m.kind))
            .filter(|m| filter.claim_key.as_ref().is_none_or(|c| &m.claim_key == c))
            .filter(|m| {
                filter
                    .prefix
                    .as_ref()
                    .is_none_or(|p| m.claim_key.as_bytes().starts_with(p.as_bytes()))
            })
            .filter(|m| filter.anchor.admits_row(m.anchor.as_deref(), m.origin_kind))
            .filter(|m| filter.author.is_none_or(|a| m.author_key_id == a))
            .filter(|m| {
                filter
                    .since
                    .as_ref()
                    .is_none_or(|t| m.created_at.as_str() >= t.as_str())
            })
            .filter(|m| {
                filter
                    .until
                    .as_ref()
                    .is_none_or(|t| m.created_at.as_str() < t.as_str())
            })
            .filter(|m| {
                after
                    .is_none_or(|p| position(m) < (p.created_at.as_str().to_owned(), p.artifact_id))
            })
            .cloned()
            .collect();
        // The fixed-width timestamp orders as its string does; newest first.
        rows.sort_by_key(|m| std::cmp::Reverse(position(m)));
        rows.truncate(limit);
        // A body-less listing carries no body, as PostgreSQL's selects
        // none (#486).
        if !filter.bodies {
            for m in &mut rows {
                m.body = String::new();
                m.format.search_text = None;
            }
        }
        Ok(rows)
    }

    async fn count_memories(
        &self,
        tenant_id: Uuid,
        filter: &ListingFilter,
        kinds: &[MemoryKind],
        cap: u64,
    ) -> Result<Vec<(MemoryKind, u64)>, StoreError> {
        let every = ListingFilter {
            kinds: Vec::new(),
            ..filter.clone()
        };
        let rows = self
            .list_memories(tenant_id, &every, None, usize::MAX)
            .await?;
        Ok(kinds
            .iter()
            .map(|k| {
                let n = rows.iter().filter(|m| m.kind == *k).count() as u64;
                (*k, n.min(cap.saturating_add(1)))
            })
            .collect())
    }

    async fn claim_key_state(
        &self,
        tenant_id: Uuid,
        workspace_id: Uuid,
        claim_key: &str,
    ) -> Result<ClaimKeyState, StoreError> {
        let Some(tenant) = self.tenant_existing(tenant_id) else {
            return Ok(ClaimKeyState::default());
        };
        let state = tenant.lock().expect("tenant lock");
        Ok(state
            .memories
            .values()
            .filter(|m| m.workspace_id == workspace_id && m.claim_key == claim_key)
            .fold(ClaimKeyState::default(), |acc, m| ClaimKeyState {
                greatest_version: acc.greatest_version.max(Some(m.version)),
                // A demoted version keeps its ordinal and releases the key:
                // a new claim continues the numbers (ADR-0089 d16, O8).
                live: acc.live || matches!(m.status, MemoryStatus::Held | MemoryStatus::Promoted),
                demoted: acc.demoted || m.status == MemoryStatus::Demoted,
            }))
    }

    async fn scan_findings(
        &self,
        tenant_id: Uuid,
        memory_ids: &[Uuid],
    ) -> Result<Vec<(Uuid, crate::types::VersionFinding)>, StoreError> {
        let Some(tenant) = self.tenant_existing(tenant_id) else {
            return Ok(Vec::new());
        };
        let state = tenant.lock().expect("tenant lock");
        Ok(state
            .findings
            .iter()
            .filter(|(id, _)| memory_ids.contains(id))
            .cloned()
            .collect())
    }

    async fn scan_backlog(
        &self,
        tenant_id: Uuid,
        current: Option<&str>,
    ) -> Result<crate::ports::ScanBacklog, StoreError> {
        let Some(tenant) = self.tenant_existing(tenant_id) else {
            return Ok(crate::ports::ScanBacklog::default());
        };
        let state = tenant.lock().expect("tenant lock");
        let older: Vec<&MemoryRecord> = state
            .memories
            .values()
            .filter(|m| m.status != MemoryStatus::Erased && m.scanned_under.as_deref() != current)
            .collect();
        let held = older
            .iter()
            .filter(|m| m.status == MemoryStatus::Held)
            .count();
        let unlisted = state
            .memories
            .values()
            .filter(|m| {
                m.status == MemoryStatus::Held
                    && m.scan_finding.is_some()
                    && !state.findings.iter().any(|(id, _)| *id == m.memory_id)
            })
            .count();
        let unapproved = state
            .memories
            .values()
            .filter(|m| {
                m.status == MemoryStatus::Promoted
                    && m.is_tip
                    && !m.retirement
                    && m.approval.is_none()
            })
            .count();
        let instructions = state
            .memories
            .values()
            .filter(|m| {
                m.status == MemoryStatus::Promoted
                    && m.is_tip
                    && !m.retirement
                    && m.kind.class().needs_person()
                    && m.approval.as_ref().and_then(|a| a.person) != Some(true)
            })
            .count();
        Ok(crate::ports::ScanBacklog {
            held_unrescanned: held as u64,
            rescan_due: older.len() as u64,
            findings_unlisted: unlisted as u64,
            promoted_unapproved: unapproved as u64,
            withdrawn_in_queue: state
                .queue
                .iter()
                .filter(|e| {
                    state
                        .memories
                        .get(&e.memory_id)
                        .is_some_and(|m| m.status == MemoryStatus::Withdrawn)
                })
                .count() as u64,
            instructions_without_person_approval: instructions as u64,
            held_successors_stranded: state
                .memories
                .values()
                .filter(|m| {
                    m.status == MemoryStatus::Held
                        && m.replaces.is_some_and(|r| {
                            !state
                                .memories
                                .get(&r)
                                .is_some_and(|t| t.status == MemoryStatus::Promoted && t.is_tip)
                        })
                })
                .count() as u64,
            // This store keeps no data keys.
            erased_keys_live: 0,
        })
    }

    async fn held_count(&self, tenant_id: Uuid, nodes: &[Uuid]) -> Result<u64, StoreError> {
        let Some(tenant) = self.tenant_existing(tenant_id) else {
            return Ok(0);
        };
        let state = tenant.lock().expect("tenant lock");
        Ok(state
            .memories
            .values()
            .filter(|m| m.status == MemoryStatus::Held && nodes.contains(&m.workspace_id))
            .count() as u64)
    }

    async fn stale_count(&self, tenant_id: Uuid, workspace_id: Uuid) -> Result<u64, StoreError> {
        let Some(tenant) = self.tenant_existing(tenant_id) else {
            return Ok(0);
        };
        let state = tenant.lock().expect("tenant lock");
        Ok(state
            .memories
            .values()
            .filter(|m| m.workspace_id == workspace_id && served_tip(m))
            .filter(|m| {
                m.source_check
                    .as_deref()
                    .and_then(SourceCheck::stale)
                    .is_some()
            })
            .count() as u64)
    }

    async fn approved_by_kind(
        &self,
        tenant_id: Uuid,
        workspace_id: Uuid,
    ) -> Result<Vec<(MemoryKind, u64)>, StoreError> {
        let Some(tenant) = self.tenant_existing(tenant_id) else {
            return Ok(Vec::new());
        };
        let state = tenant.lock().expect("tenant lock");
        // One served tip per claim (ADR-0025 d10), so a tip is a claim.
        let mut counts: Vec<(MemoryKind, u64)> = Vec::new();
        for m in state
            .memories
            .values()
            .filter(|m| m.workspace_id == workspace_id && served_tip(m))
        {
            match counts.iter_mut().find(|(k, _)| *k == m.kind) {
                Some((_, n)) => *n += 1,
                None => counts.push((m.kind, 1)),
            }
        }
        counts.sort_by_key(|(k, _)| k.as_str());
        Ok(counts)
    }

    async fn claim_latest_readable(
        &self,
        tenant_id: Uuid,
        workspace_id: Uuid,
        claim_key: &str,
        own_key_ids: &[Uuid],
        reads_promoted: bool,
    ) -> Result<Option<u32>, StoreError> {
        let Some(tenant) = self.tenant_existing(tenant_id) else {
            return Ok(None);
        };
        let state = tenant.lock().expect("tenant lock");
        Ok(state
            .memories
            .values()
            .filter(|m| m.workspace_id == workspace_id && m.claim_key == claim_key)
            .filter(|m| {
                let own = own_key_ids.contains(&m.author_key_id);
                match m.status {
                    MemoryStatus::Promoted => reads_promoted || own,
                    MemoryStatus::Held => own,
                    _ => false,
                }
            })
            .map(|m| m.version)
            .max())
    }

    async fn fix(
        &self,
        tenant_id: Uuid,
        fix_id: Uuid,
    ) -> Result<Option<crate::types::FixRecord>, StoreError> {
        Ok(self.tenant_existing(tenant_id).and_then(|tenant| {
            tenant
                .lock()
                .expect("tenant lock")
                .fixes
                .get(&fix_id)
                .cloned()
        }))
    }

    async fn fixes(
        &self,
        tenant_id: Uuid,
        unconfirmed_only: bool,
    ) -> Result<Vec<crate::types::FixRecord>, StoreError> {
        let Some(tenant) = self.tenant_existing(tenant_id) else {
            return Ok(Vec::new());
        };
        let state = tenant.lock().expect("tenant lock");
        let mut all: Vec<crate::types::FixRecord> = state
            .fixes
            .values()
            .filter(|f| !unconfirmed_only || f.state == crate::types::FixState::Unconfirmed)
            // A rollback's members are settled with it and listed in it.
            .filter(|f| f.parent_id.is_none())
            .cloned()
            .collect();
        all.sort_by(|a, b| (a.fixed_at.as_str(), a.fix_id).cmp(&(b.fixed_at.as_str(), b.fix_id)));
        Ok(all)
    }

    async fn admin_act(
        &self,
        tenant_id: Uuid,
        act_id: Uuid,
    ) -> Result<Option<crate::types::AdminActRecord>, StoreError> {
        let Some(tenant) = self.tenant_existing(tenant_id) else {
            return Ok(None);
        };
        let state = tenant.lock().expect("tenant lock");
        Ok(state.admin_acts.get(&act_id).cloned())
    }

    async fn admin_acts(
        &self,
        tenant_id: Uuid,
        filter: Option<oml_domain::admin_act::AdminActState>,
    ) -> Result<Vec<crate::types::AdminActRecord>, StoreError> {
        let Some(tenant) = self.tenant_existing(tenant_id) else {
            return Ok(Vec::new());
        };
        let state = tenant.lock().expect("tenant lock");
        let mut all: Vec<crate::types::AdminActRecord> = state
            .admin_acts
            .values()
            .filter(|a| filter.is_none_or(|f| a.state == f))
            .cloned()
            .collect();
        all.sort_by(|a, b| (a.at.as_str(), a.act_id).cmp(&(b.at.as_str(), b.act_id)));
        Ok(all)
    }

    async fn record_authentication(
        &self,
        tenant_id: Uuid,
        key_id: Uuid,
        day: &str,
        count: u64,
    ) -> Result<(), StoreError> {
        if self.fail_authentication_writes.load(Ordering::SeqCst) {
            return Err(StoreError::Backend(
                "the authentication row could not be written".to_owned(),
            ));
        }
        let tenant = self.tenant(tenant_id);
        let mut state = tenant.lock().expect("tenant lock");
        *state
            .authentications
            .entry((key_id, day.to_owned()))
            .or_default() += count;
        Ok(())
    }

    async fn admin_keys_authenticated_since(
        &self,
        tenant_id: Uuid,
        since_day: &str,
    ) -> Result<u64, StoreError> {
        let Some(tenant) = self.tenant_existing(tenant_id) else {
            return Ok(0);
        };
        let state = tenant.lock().expect("tenant lock");
        let keys: std::collections::BTreeSet<Uuid> = state
            .authentications
            .keys()
            .filter(|(key, day)| {
                day.as_str() >= since_day
                    && state.keys.get(key).is_some_and(|k| k.role == Role::Admin)
            })
            .map(|(key, _)| *key)
            .collect();
        Ok(keys.len() as u64)
    }

    async fn authentication_coverage(
        &self,
    ) -> Result<crate::types::AuthenticationCoverage, StoreError> {
        let held = self.heartbeat_days.lock().expect("heartbeat lock");
        let keep = usize::try_from(crate::types::HEARTBEAT_DAYS_READ).unwrap_or(usize::MAX);
        let heartbeat_days: Vec<String> = held
            .iter()
            .skip(held.len().saturating_sub(keep))
            .cloned()
            .collect();
        drop(held);
        let installed_at = self
            .authentications_installed_at
            .lock()
            .expect("installed lock")
            .clone()
            // Unset, the table was installed when the store was made, as a
            // fresh database's 0076 is: at the fixed clock's start, never
            // the epoch, so a test with no older install set meets
            // `log_too_short` as Postgres would (review finding store-10).
            .unwrap_or_else(|| {
                EventTime::parse(FIXED_CLOCK_START).expect("the fixed clock's start")
            });
        Ok(crate::types::AuthenticationCoverage {
            heartbeat_days,
            installed_at,
        })
    }

    async fn record_heartbeat(&self, day: &str) -> Result<(), StoreError> {
        self.heartbeat_days
            .lock()
            .expect("heartbeat lock")
            .insert(day.to_owned());
        Ok(())
    }

    async fn purge_authentications(
        &self,
        tenant_id: Uuid,
        before_day: &str,
    ) -> Result<u64, StoreError> {
        let Some(tenant) = self.tenant_existing(tenant_id) else {
            return Ok(0);
        };
        let mut state = tenant.lock().expect("tenant lock");
        let before = state.authentications.len();
        state
            .authentications
            .retain(|(_, day), _| day.as_str() >= before_day);
        Ok((before - state.authentications.len()) as u64)
    }

    async fn operator_recoveries(
        &self,
        tenant_id: Uuid,
        filter: Option<crate::types::RecoveryState>,
    ) -> Result<Vec<crate::types::RecoveryRecord>, StoreError> {
        let Some(tenant) = self.tenant_existing(tenant_id) else {
            return Ok(Vec::new());
        };
        let state = tenant.lock().expect("tenant lock");
        Ok(state
            .recoveries
            .iter()
            .filter(|r| filter.is_none_or(|f| r.state == f))
            .cloned()
            .collect())
    }

    async fn person_disabled(&self, tenant_id: Uuid, user: &Name) -> Result<bool, StoreError> {
        let Some(state) = self.tenant_existing(tenant_id) else {
            return Ok(false);
        };
        let state = state.lock().expect("tenant lock");
        Ok(state
            .web_entries
            .values()
            .any(|e| &e.user == user && e.disabled_at.is_some()))
    }

    async fn admin_standing(
        &self,
        tenant_id: Uuid,
    ) -> Result<crate::types::AdminStanding, StoreError> {
        // A tenant with no state reads as no tenant, never as `sole_admin`,
        // which would let widening take effect at once (review finding
        // store-7).
        let Some(tenant) = self.tenant_existing(tenant_id) else {
            return Err(StoreError::Backend(format!(
                "admin standing: tenant {tenant_id} has no row"
            )));
        };
        let state = tenant.lock().expect("tenant lock");
        let mut persons: Vec<crate::types::AdminPerson> = state
            .web_entries
            .iter()
            .filter(|(_, e)| e.admin && !e.pending)
            .filter_map(|(hash, e)| {
                Some(crate::types::AdminPerson {
                    user: e.user.clone(),
                    admin_since: state.admin_since.get(hash)?.clone(),
                    disabled: e.disabled_at.is_some(),
                })
            })
            .collect();
        persons.sort_by(|a, b| a.user.as_str().cmp(b.user.as_str()));
        Ok(crate::types::AdminStanding {
            sole_admin: !state.had_two_admins || self.keep_sole_admin.load(Ordering::SeqCst),
            persons,
        })
    }

    /// No release exists until R3 (ADR-0085), so no version is a member.
    async fn member_of_no_release(
        &self,
        _tenant_id: Uuid,
        _memory_id: Uuid,
    ) -> Result<bool, StoreError> {
        Ok(true)
    }

    async fn notices(
        &self,
        tenant_id: Uuid,
        recipient: &Name,
        dismissed: bool,
    ) -> Result<Vec<crate::types::NoticeRecord>, StoreError> {
        Ok(self
            .tenant_existing(tenant_id)
            .map(|tenant| {
                tenant
                    .lock()
                    .expect("tenant lock")
                    .notices
                    .iter()
                    .filter(|n| {
                        &n.recipient == recipient && (dismissed || n.dismissed_at.is_none())
                    })
                    .cloned()
                    .collect()
            })
            .unwrap_or_default())
    }

    async fn admin_read_counts(
        &self,
        tenant_id: Uuid,
        person: &Name,
    ) -> Result<Vec<crate::types::AdminReadCount>, StoreError> {
        Ok(self
            .tenant_existing(tenant_id)
            .map(|tenant| {
                tenant
                    .lock()
                    .expect("tenant lock")
                    .admin_read_counts
                    .iter()
                    .filter(|((p, _), _)| p == person)
                    .map(|((_, month), reads)| crate::types::AdminReadCount {
                        month: month.clone(),
                        reads: *reads,
                    })
                    .collect()
            })
            .unwrap_or_default())
    }

    async fn investigation(
        &self,
        tenant_id: Uuid,
        investigation_id: Uuid,
    ) -> Result<Option<crate::types::Investigation>, StoreError> {
        Ok(self.tenant_existing(tenant_id).and_then(|tenant| {
            tenant
                .lock()
                .expect("tenant lock")
                .investigations
                .get(&investigation_id)
                .cloned()
        }))
    }

    async fn investigations(
        &self,
        tenant_id: Uuid,
        key_id: Option<Uuid>,
        open_only: bool,
    ) -> Result<Vec<crate::types::Investigation>, StoreError> {
        let Some(tenant) = self.tenant_existing(tenant_id) else {
            return Ok(Vec::new());
        };
        let state = tenant.lock().expect("tenant lock");
        let mut all: Vec<crate::types::Investigation> = state
            .investigations
            .values()
            .filter(|i| key_id.is_none_or(|k| i.key_id == k))
            .filter(|i| !open_only || i.closed_at.is_none())
            .cloned()
            .collect();
        all.sort_by(|a, b| {
            (a.opened_at.as_str(), a.investigation_id)
                .cmp(&(b.opened_at.as_str(), b.investigation_id))
        });
        Ok(all)
    }

    async fn valid_until_before(
        &self,
        tenant_id: Uuid,
        memory_id: Uuid,
    ) -> Result<Option<Option<oml_domain::valid_time::ValidEnd>>, StoreError> {
        Ok(self.tenant_existing(tenant_id).and_then(|tenant| {
            tenant
                .lock()
                .expect("tenant lock")
                .valid_until_before
                .get(&memory_id)
                .cloned()
        }))
    }

    async fn claim_versions(
        &self,
        tenant_id: Uuid,
        workspace_id: Uuid,
        claim_key: &str,
    ) -> Result<Vec<MemoryRecord>, StoreError> {
        let Some(tenant) = self.tenant_existing(tenant_id) else {
            return Ok(Vec::new());
        };
        let state = tenant.lock().expect("tenant lock");
        let mut versions: Vec<MemoryRecord> = state
            .memories
            .values()
            .filter(|m| m.workspace_id == workspace_id && m.claim_key == claim_key)
            .cloned()
            .collect();
        versions.sort_by_key(|m| m.version);
        Ok(versions)
    }

    async fn claim_tip(
        &self,
        tenant_id: Uuid,
        workspace_id: Uuid,
        claim_key: &str,
    ) -> Result<Option<MemoryRecord>, StoreError> {
        let Some(tenant) = self.tenant_existing(tenant_id) else {
            return Ok(None);
        };
        let state = tenant.lock().expect("tenant lock");
        Ok(state
            .memories
            .values()
            .find(|m| {
                m.workspace_id == workspace_id
                    && m.claim_key == claim_key
                    && m.is_tip
                    && m.status == MemoryStatus::Promoted
            })
            .cloned())
    }

    async fn held_successors(
        &self,
        tenant_id: Uuid,
        replaced: Uuid,
    ) -> Result<Vec<MemoryRecord>, StoreError> {
        let Some(tenant) = self.tenant_existing(tenant_id) else {
            return Ok(Vec::new());
        };
        let state = tenant.lock().expect("tenant lock");
        let mut held: Vec<MemoryRecord> = state
            .memories
            .values()
            .filter(|m| m.status == MemoryStatus::Held && m.replaces == Some(replaced))
            .cloned()
            .collect();
        held.sort_by(|a, b| {
            (a.created_at.as_str(), a.memory_id).cmp(&(b.created_at.as_str(), b.memory_id))
        });
        Ok(held)
    }

    async fn review_claim_next(
        &self,
        tenant_id: Uuid,
        reviewer_principal: &str,
        reviewer_key_id: Uuid,
        workspaces: &[Uuid],
        lane: ReviewLane,
    ) -> Result<Option<MemoryRecord>, StoreError> {
        let Some(tenant) = self.tenant_existing(tenant_id) else {
            return Ok(None);
        };
        let mut state = tenant.lock().expect("tenant lock");
        let TenantState {
            queue,
            memories,
            keys,
            workspaces: nodes,
            ..
        } = &mut *state;
        let person_root = keys
            .get(&reviewer_key_id)
            .and_then(|k| person_root_in(nodes, k));
        // Every entry this reviewer may judge, in queue order, then the one
        // served: the first, or in the person lane the lowest turn, round-
        // robin across author keys, the older first within a turn (ADR-0074
        // d19; the operator, 2026-11-17).
        let mut candidates: Vec<(usize, Uuid)> = Vec::new();
        for (position, entry) in queue.iter().enumerate() {
            if entry.claimed_by.is_some_and(|k| k != reviewer_key_id) {
                continue;
            }
            let Some(memory) = memories.get(&entry.memory_id) else {
                continue;
            };
            if !workspaces.contains(&memory.workspace_id) {
                continue;
            }
            // Never serve a row the reviewer's lineage excludes
            // (admission.md review; R2 is re-checked at verdict time).
            if memory
                .lineage_principals
                .iter()
                .any(|p| p == reviewer_principal)
                || memory.lineage_key_ids.contains(&reviewer_key_id)
            {
                continue;
            }
            // Nor a held successor whose target has a held rival this
            // reviewer authored (roles-and-keys.md rival successors;
            // ADR-0025 d10).
            if memory.replaces.is_some()
                && memories.values().any(|r| {
                    r.memory_id != memory.memory_id
                        && r.status == MemoryStatus::Held
                        && r.replaces == memory.replaces
                        && r.workspace_id == memory.workspace_id
                        && r.claim_key == memory.claim_key
                        && (r.author_key_id == reviewer_key_id
                            || r.author_principal == reviewer_principal)
                })
            {
                continue;
            }
            if !lane.admits(needs_person_row(memories, memory)) {
                continue;
            }
            // R2 by person: a row the reviewer's own person wrote is served
            // only inside that person's root (ADR-0001 d5; ADR-0082 d7).
            if same_person_outside_root(nodes, person_root, memory) {
                continue;
            }
            candidates.push((position, memory.author_key_id));
        }
        let chosen = if lane == ReviewLane::Person {
            // Each lane row's turn: its place among its author's lane rows
            // in these workspaces, claimed or not, in queue (age) order.
            let mut seen: BTreeMap<Uuid, usize> = BTreeMap::new();
            let mut turns: BTreeMap<usize, usize> = BTreeMap::new();
            for (position, entry) in queue.iter().enumerate() {
                let Some(memory) = memories.get(&entry.memory_id) else {
                    continue;
                };
                if !workspaces.contains(&memory.workspace_id)
                    || !lane.admits(needs_person_row(memories, memory))
                {
                    continue;
                }
                let turn = seen.entry(memory.author_key_id).or_default();
                *turn += 1;
                turns.insert(position, *turn);
            }
            candidates
                .iter()
                .map(|(position, _)| {
                    (
                        turns.get(position).copied().unwrap_or(usize::MAX),
                        *position,
                    )
                })
                .min()
                .map(|(_, position)| position)
        } else {
            candidates.first().map(|(position, _)| *position)
        };
        let Some(position) = chosen else {
            return Ok(None);
        };
        let entry = &mut queue[position];
        entry.claimed_by = Some(reviewer_key_id);
        Ok(memories.get(&entry.memory_id).cloned())
    }

    async fn review_claimed(
        &self,
        tenant_id: Uuid,
        reviewer_key_id: Uuid,
        lane: ReviewLane,
    ) -> Result<Vec<Uuid>, StoreError> {
        let Some(tenant) = self.tenant_existing(tenant_id) else {
            return Ok(Vec::new());
        };
        let state = tenant.lock().expect("tenant lock");
        Ok(state
            .queue
            .iter()
            .filter(|e| e.claimed_by == Some(reviewer_key_id))
            .filter(|e| {
                state
                    .memories
                    .get(&e.memory_id)
                    .is_some_and(|m| lane.admits(needs_person_row(&state.memories, m)))
            })
            .map(|e| e.memory_id)
            .take(2)
            .collect())
    }

    async fn review_held(
        &self,
        tenant_id: Uuid,
        reviewer_principal: &str,
        reviewer_key_id: Uuid,
        filter: &HeldFilter,
        after: Option<&ListingPosition>,
        limit: usize,
    ) -> Result<Vec<HeldRow>, StoreError> {
        let Some(tenant) = self.tenant_existing(tenant_id) else {
            return Ok(Vec::new());
        };
        let state = tenant.lock().expect("tenant lock");
        let memories = &state.memories;
        let person_root = state
            .keys
            .get(&reviewer_key_id)
            .and_then(|k| person_root_in(&state.workspaces, k));
        // The double keeps no `held_since`: a row is held when it is
        // captured, so its `created_at` stands in for it.
        let mut rows: Vec<HeldRow> = state
            .queue
            .iter()
            .filter(|e| e.claimed_by.is_none_or(|k| k == reviewer_key_id))
            .filter_map(|e| memories.get(&e.memory_id))
            .filter(|m| filter.nodes.contains(&m.workspace_id))
            .filter(|m| {
                !m.lineage_principals.iter().any(|p| p == reviewer_principal)
                    && !m.lineage_key_ids.contains(&reviewer_key_id)
            })
            .filter(|m| {
                m.replaces.is_none()
                    || !memories.values().any(|r| {
                        r.memory_id != m.memory_id
                            && r.status == MemoryStatus::Held
                            && r.replaces == m.replaces
                            && r.workspace_id == m.workspace_id
                            && r.claim_key == m.claim_key
                            && (r.author_key_id == reviewer_key_id
                                || r.author_principal == reviewer_principal)
                    })
            })
            .filter(|m| filter.author_key_id.is_none_or(|k| k == m.author_key_id))
            .filter(|m| {
                filter
                    .claim_key_prefix
                    .as_deref()
                    .is_none_or(|p| m.claim_key.starts_with(p))
            })
            .filter(|m| filter.lane.admits(needs_person_row(memories, m)))
            // R2 by person, as review_claim_next serves it (ADR-0001 d5;
            // ADR-0082 d7).
            .filter(|m| !same_person_outside_root(&state.workspaces, person_root, m))
            .filter(|m| {
                after.is_none_or(|a| {
                    (m.created_at.as_str(), m.memory_id) > (a.created_at.as_str(), a.artifact_id)
                })
            })
            .map(|m| HeldRow {
                memory: m.clone(),
                held_since: m.created_at.clone(),
            })
            .collect();
        rows.sort_by(|a, b| {
            (a.held_since.as_str(), a.memory.memory_id)
                .cmp(&(b.held_since.as_str(), b.memory.memory_id))
        });
        rows.truncate(limit);
        Ok(rows)
    }

    async fn review_held_authors(
        &self,
        tenant_id: Uuid,
        reviewer_principal: &str,
        reviewer_key_id: Uuid,
        filter: &HeldFilter,
    ) -> Result<Vec<(Uuid, u64)>, StoreError> {
        let rows = self
            .review_held(
                tenant_id,
                reviewer_principal,
                reviewer_key_id,
                filter,
                None,
                usize::MAX,
            )
            .await?;
        let mut counts: BTreeMap<Uuid, u64> = BTreeMap::new();
        for row in rows {
            *counts.entry(row.memory.author_key_id).or_default() += 1;
        }
        Ok(counts.into_iter().collect())
    }

    async fn key_by_hash(&self, key_hash: &str) -> Result<Option<KeyRecord>, StoreError> {
        let tenants: Vec<_> = self
            .tenants
            .lock()
            .expect("tenants lock")
            .values()
            .cloned()
            .collect();
        for tenant in tenants {
            let state = tenant.lock().expect("tenant lock");
            // One equality lookup on a hash: a connector key has none.
            if let Some(key) = state
                .keys
                .values()
                .find(|k| k.key_hash.as_deref() == Some(key_hash))
            {
                if key.revoked_at.is_some() {
                    return Ok(None);
                }
                return Ok(Some(served_key(&state, key)));
            }
        }
        Ok(None)
    }

    async fn key_by_previous_hash(
        &self,
        key_hash: &str,
    ) -> Result<Option<(KeyRecord, EventTime)>, StoreError> {
        let tenants: Vec<_> = self
            .tenants
            .lock()
            .expect("tenants lock")
            .values()
            .cloned()
            .collect();
        for tenant in tenants {
            let state = tenant.lock().expect("tenant lock");
            if let Some((key_id, (_, until))) = state
                .previous_hashes
                .iter()
                .find(|(_, (hash, _))| hash == key_hash)
            {
                return Ok(state
                    .keys
                    .get(key_id)
                    .filter(|k| k.revoked_at.is_none())
                    .map(|k| (served_key(&state, k), until.clone())));
            }
        }
        Ok(None)
    }

    async fn key_previous_valid_until(
        &self,
        tenant_id: Uuid,
        key_id: Uuid,
    ) -> Result<Option<EventTime>, StoreError> {
        let Some(state) = self.tenant_existing(tenant_id) else {
            return Ok(None);
        };
        let state = state.lock().expect("tenant lock");
        Ok(state
            .previous_hashes
            .get(&key_id)
            .map(|(_, until)| until.clone()))
    }

    async fn key_access(
        &self,
        tenant_id: Uuid,
        key_id: Uuid,
    ) -> Result<Option<KeyAccess>, StoreError> {
        let Some(tenant) = self.tenant_existing(tenant_id) else {
            return Ok(None);
        };
        let state = tenant.lock().expect("tenant lock");
        // The tenant's public nodes, read in the same snapshot (ADR-0098
        // d1).
        let public_nodes: Vec<Uuid> = state
            .workspaces
            .values()
            .filter(|w| w.public)
            .map(|w| w.workspace_id)
            .collect();
        Ok(state.access.get(&key_id).cloned().map(|mut access| {
            access.public_nodes = public_nodes;
            access
        }))
    }

    async fn resolve_name(
        &self,
        tenant_id: Uuid,
        kind: NamedKind,
        name: &Name,
    ) -> Result<Option<Uuid>, StoreError> {
        self.name_lookups.fetch_add(1, Ordering::SeqCst);
        // This store keeps operator keys under the provider tenant; their
        // names are the provider's namespace, which no tenant read consults
        // (ADR-0026 d4).
        if tenant_id == PROVIDER_TENANT {
            return Ok(None);
        }
        let Some(tenant) = self.tenant_existing(tenant_id) else {
            return Ok(None);
        };
        let state = tenant.lock().expect("tenant lock");
        Ok(match kind {
            // The shared namespace alone (ADR-0044 d5).
            NamedKind::Workspace => state
                .workspaces
                .values()
                .find(|w| w.namespace.is_none() && &w.name == name)
                .map(|w| w.workspace_id),
            NamedKind::Crew => state
                .crews
                .values()
                .find(|c| &c.name == name)
                .map(|c| c.crew_id),
            NamedKind::Key => state
                .keys
                .values()
                .find(|k| k.name.as_ref() == Some(name))
                .map(|k| k.key_id),
            // A tenant's name is in the deployment's namespace.
            NamedKind::Tenant => None,
        })
    }

    async fn resolve_user_workspace(
        &self,
        tenant_id: Uuid,
        user_root: Uuid,
        name: &Name,
    ) -> Result<Option<Uuid>, StoreError> {
        self.name_lookups.fetch_add(1, Ordering::SeqCst);
        let Some(tenant) = self.tenant_existing(tenant_id) else {
            return Ok(None);
        };
        let state = tenant.lock().expect("tenant lock");
        Ok(state
            .workspaces
            .values()
            .find(|w| w.namespace == Some(user_root) && &w.name == name)
            .map(|w| w.workspace_id))
    }

    async fn crew(&self, tenant_id: Uuid, crew_id: Uuid) -> Result<Option<CrewRecord>, StoreError> {
        let Some(tenant) = self.tenant_existing(tenant_id) else {
            return Ok(None);
        };
        let state = tenant.lock().expect("tenant lock");
        Ok(state.crews.get(&crew_id).cloned())
    }

    async fn crews(&self, tenant_id: Uuid) -> Result<Vec<CrewRecord>, StoreError> {
        let Some(tenant) = self.tenant_existing(tenant_id) else {
            return Ok(Vec::new());
        };
        let state = tenant.lock().expect("tenant lock");
        let mut crews: Vec<CrewRecord> = state.crews.values().cloned().collect();
        // `str` orders by its bytes.
        crews.sort_by(|a, b| a.name.as_str().cmp(b.name.as_str()));
        Ok(crews)
    }

    async fn key(&self, tenant_id: Uuid, key_id: Uuid) -> Result<Option<KeyRecord>, StoreError> {
        if self
            .vanished_keys
            .lock()
            .expect("vanished lock")
            .contains(&key_id)
        {
            return Ok(None);
        }
        let Some(tenant) = self.tenant_existing(tenant_id) else {
            return Ok(None);
        };
        let state = tenant.lock().expect("tenant lock");
        Ok(state.keys.get(&key_id).map(|k| served_key(&state, k)))
    }

    async fn key_references(
        &self,
        tenant_id: Uuid,
        key_id: Uuid,
    ) -> Result<Option<KeyReferences>, StoreError> {
        let Some(key) = self.key(tenant_id, key_id).await? else {
            return Ok(None);
        };
        let tenant_name = self
            .tenant_names
            .lock()
            .expect("tenant names lock")
            .get(&tenant_id)
            .cloned()
            .ok_or_else(|| StoreError::Backend(format!("tenant {tenant_id} has no name")))?;
        // The walk and the crew read are the port's own: the double answers
        // what they answer, where the adapter reads all three in one query.
        let default_workspace = match key.default_workspace {
            Some(workspace_id) => {
                let ancestry = self
                    .workspace_ancestry(tenant_id, workspace_id)
                    .await?
                    .unwrap_or_default();
                let path = ancestry
                    .iter()
                    .rev()
                    .map(|w| w.name.as_str())
                    .collect::<Vec<_>>()
                    .join(".");
                // A default the tenant does not hold fails closed, as the
                // adapter's read does.
                let node = ancestry.into_iter().next().ok_or_else(|| {
                    StoreError::Backend(format!(
                        "key {key_id}'s default workspace {workspace_id} is not this tenant's"
                    ))
                })?;
                Some(WorkspaceRef {
                    id: node.workspace_id,
                    name: node.name,
                    path,
                })
            }
            None => None,
        };
        let crew = match key.crew_id {
            Some(crew_id) => self.crew(tenant_id, crew_id).await?.map(|c| NamedRef {
                id: c.crew_id,
                name: c.name,
            }),
            None => None,
        };
        let user = match key.user {
            Some(root) => self.workspace(tenant_id, root).await?.map(|w| NamedRef {
                id: w.workspace_id,
                name: w.name,
            }),
            None => None,
        };
        Ok(Some(KeyReferences {
            tenant: NamedRef {
                id: tenant_id,
                name: tenant_name,
            },
            default_workspace,
            crew,
            user,
        }))
    }

    async fn unnamed_rows(&self, tenant_id: Uuid) -> Result<UnnamedRows, StoreError> {
        let Some(tenant) = self.tenant_existing(tenant_id) else {
            return Ok(UnnamedRows::default());
        };
        let state = tenant.lock().expect("tenant lock");
        let mut keys: Vec<Uuid> = state
            .keys
            .values()
            .filter(|k| k.name.is_none())
            .map(|k| k.key_id)
            .collect();
        keys.sort_unstable();
        Ok(UnnamedRows {
            tenant: !state.events.is_empty()
                && !self
                    .tenant_names
                    .lock()
                    .expect("tenant names lock")
                    .contains_key(&tenant_id),
            workspaces: state.unnamed_workspaces.keys().copied().collect(),
            keys,
        })
    }

    async fn public_workspaces(&self, tenant_id: Uuid) -> Result<Vec<WorkspaceRecord>, StoreError> {
        let Some(tenant) = self.tenant_existing(tenant_id) else {
            return Ok(Vec::new());
        };
        let state = tenant.lock().expect("tenant lock");
        let mut nodes: Vec<WorkspaceRecord> = state
            .workspaces
            .values()
            .filter(|w| w.public)
            .cloned()
            .collect();
        nodes.sort_by(|a, b| a.name.as_str().as_bytes().cmp(b.name.as_str().as_bytes()));
        Ok(nodes)
    }

    async fn workspace(
        &self,
        tenant_id: Uuid,
        workspace_id: Uuid,
    ) -> Result<Option<WorkspaceRecord>, StoreError> {
        let Some(tenant) = self.tenant_existing(tenant_id) else {
            return Ok(None);
        };
        let state = tenant.lock().expect("tenant lock");
        require_named(&state, workspace_id)?;
        Ok(state.workspaces.get(&workspace_id).cloned())
    }

    async fn workspace_ancestry(
        &self,
        tenant_id: Uuid,
        workspace_id: Uuid,
    ) -> Result<Option<Vec<WorkspaceRecord>>, StoreError> {
        self.ancestry_reads.fetch_add(1, Ordering::SeqCst);
        let Some(tenant) = self.tenant_existing(tenant_id) else {
            return Ok(None);
        };
        let state = tenant.lock().expect("tenant lock");
        require_named(&state, workspace_id)?;
        let Some(node) = state.workspaces.get(&workspace_id) else {
            return Ok(None);
        };
        let mut ancestry = vec![node.clone()];
        let mut parent = node.parent_id;
        while let Some(parent_id) = parent {
            require_named(&state, parent_id)?;
            // A walk that leaves the tenant before the root would drop
            // ancestors' grants and denials; refuse it instead.
            let Some(next) = state.workspaces.get(&parent_id) else {
                return Err(StoreError::Backend(format!(
                    "the ancestry of {workspace_id} names parent {parent_id}, \
                     which this tenant does not hold"
                )));
            };
            ancestry.push(next.clone());
            parent = next.parent_id;
        }
        Ok(Some(ancestry))
    }

    async fn workspace_subtree(
        &self,
        tenant_id: Uuid,
        workspace_id: Uuid,
    ) -> Result<Vec<WorkspaceRecord>, StoreError> {
        let Some(tenant) = self.tenant_existing(tenant_id) else {
            return Ok(Vec::new());
        };
        let state = tenant.lock().expect("tenant lock");
        require_named(&state, workspace_id)?;
        let Some(node) = state.workspaces.get(&workspace_id) else {
            return Ok(Vec::new());
        };
        let mut subtree = vec![node.clone()];
        let mut depth = vec![workspace_id];
        while !depth.is_empty() {
            require_no_unnamed_child(&state, &depth)?;
            // The map iterates in id order, so each depth comes out in id
            // order.
            let next: Vec<WorkspaceRecord> = state
                .workspaces
                .values()
                .filter(|w| w.parent_id.is_some_and(|p| depth.contains(&p)))
                .cloned()
                .collect();
            depth = next.iter().map(|w| w.workspace_id).collect();
            subtree.extend(next);
        }
        Ok(subtree)
    }

    async fn workspace_holds_promoted(
        &self,
        tenant_id: Uuid,
        workspace_id: Uuid,
    ) -> Result<bool, StoreError> {
        let Some(tenant) = self.tenant_existing(tenant_id) else {
            return Ok(false);
        };
        let state = tenant.lock().expect("tenant lock");
        Ok(state.memories.values().any(|m| {
            m.workspace_id == workspace_id
                && m.status == MemoryStatus::Promoted
                && m.is_tip
                && !m.retirement
        }))
    }

    async fn workspace_children(
        &self,
        tenant_id: Uuid,
        workspace_id: Uuid,
    ) -> Result<Vec<WorkspaceRecord>, StoreError> {
        if self.fail_next_children.swap(false, Ordering::SeqCst) {
            return Err(StoreError::Backend(
                "the connection was lost reading the children".to_owned(),
            ));
        }
        let Some(tenant) = self.tenant_existing(tenant_id) else {
            return Ok(Vec::new());
        };
        let state = tenant.lock().expect("tenant lock");
        require_no_unnamed_child(&state, &[workspace_id])?;
        let mut children: Vec<WorkspaceRecord> = state
            .workspaces
            .values()
            .filter(|w| w.parent_id == Some(workspace_id))
            .cloned()
            .collect();
        // `str` orders by its bytes.
        children.sort_by(|a, b| {
            (a.name.as_str(), a.workspace_id).cmp(&(b.name.as_str(), b.workspace_id))
        });
        Ok(children)
    }

    async fn transition(
        &self,
        tenant_id: Uuid,
        transition_id: Uuid,
    ) -> Result<Option<TransitionRecord>, StoreError> {
        let Some(tenant) = self.tenant_existing(tenant_id) else {
            return Ok(None);
        };
        let state = tenant.lock().expect("tenant lock");
        Ok(state
            .transitions
            .get(&transition_id)
            .map(|(_, row)| row.clone()))
    }

    async fn release(
        &self,
        tenant_id: Uuid,
        release_id: Uuid,
    ) -> Result<Option<oml_domain::release::ReleaseRecord>, StoreError> {
        let Some(tenant) = self.tenant_existing(tenant_id) else {
            return Ok(None);
        };
        let state = tenant.lock().expect("tenant lock");
        Ok(state.releases.get(&release_id).map(|(r, _)| r.clone()))
    }

    async fn releases(
        &self,
        tenant_id: Uuid,
        workspace_id: Option<Uuid>,
        wanted: Option<oml_domain::release::ReleaseState>,
    ) -> Result<Vec<oml_domain::release::ReleaseRecord>, StoreError> {
        let Some(tenant) = self.tenant_existing(tenant_id) else {
            return Ok(Vec::new());
        };
        let state = tenant.lock().expect("tenant lock");
        let mut rows: Vec<_> = state
            .releases
            .values()
            .map(|(r, _)| r)
            .filter(|r| workspace_id.is_none_or(|w| r.workspace_id == w))
            .filter(|r| wanted.is_none_or(|s| r.state == s))
            .cloned()
            .collect();
        rows.sort_by_key(|r| (r.proposed_seq, r.release_id));
        Ok(rows)
    }

    async fn release_members(
        &self,
        tenant_id: Uuid,
        release_id: Uuid,
    ) -> Result<Vec<oml_domain::release::ReleaseMember>, StoreError> {
        self.manifest_reads.fetch_add(1, Ordering::SeqCst);
        let Some(tenant) = self.tenant_existing(tenant_id) else {
            return Ok(Vec::new());
        };
        let state = tenant.lock().expect("tenant lock");
        Ok(state
            .releases
            .get(&release_id)
            .map(|(_, m)| m.clone())
            .unwrap_or_default())
    }

    async fn stranded_skills(
        &self,
        tenant_id: Uuid,
        limit: usize,
    ) -> Result<Vec<(Uuid, String)>, StoreError> {
        let Some(tenant) = self.tenant_existing(tenant_id) else {
            return Ok(Vec::new());
        };
        let state = tenant.lock().expect("tenant lock");
        let tip_left = |m: &MemoryRecord| {
            state.memories.values().any(|p| {
                p.workspace_id == m.workspace_id
                    && p.claim_key == m.claim_key
                    && p.status == MemoryStatus::Promoted
                    && p.is_tip
            })
        };
        let named: BTreeSet<(Uuid, String)> = state
            .memories
            .values()
            .filter(|m| {
                m.status == MemoryStatus::Held
                    && m.kind == MemoryKind::Skill
                    && m.replaces.is_some_and(|r| {
                        !state
                            .memories
                            .get(&r)
                            .is_some_and(|t| t.status == MemoryStatus::Promoted && t.is_tip)
                    })
                    && !tip_left(m)
            })
            .filter_map(|m| match m.kind_fields.as_deref() {
                Some(KindFields::Skill { name, .. }) => Some((m.workspace_id, name.clone())),
                _ => None,
            })
            .collect();
        Ok(named.into_iter().take(limit).collect())
    }

    async fn release_member(
        &self,
        tenant_id: Uuid,
        release_id: Uuid,
        workspace_id: Uuid,
        claim_key: &str,
    ) -> Result<Option<oml_domain::release::ReleaseMember>, StoreError> {
        let Some(tenant) = self.tenant_existing(tenant_id) else {
            return Ok(None);
        };
        let state = tenant.lock().expect("tenant lock");
        Ok(state.releases.get(&release_id).and_then(|(_, members)| {
            members
                .iter()
                .find(|m| m.workspace_id == workspace_id && m.claim_key == claim_key)
                .cloned()
        }))
    }

    async fn latest_published(
        &self,
        tenant_id: Uuid,
        workspace_id: Uuid,
    ) -> Result<Option<oml_domain::release::ReleaseRecord>, StoreError> {
        let Some(tenant) = self.tenant_existing(tenant_id) else {
            return Ok(None);
        };
        let state = tenant.lock().expect("tenant lock");
        let chain = mem_ancestry(&state, workspace_id);
        let releases: Vec<_> = state
            .releases
            .values()
            .map(|(r, _)| r)
            .filter(|r| chain.contains(&r.workspace_id))
            .cloned()
            .collect();
        let pointers: Vec<_> = chain
            .iter()
            .filter_map(|w| state.release_pointers.get(w).cloned())
            .collect();
        Ok(oml_domain::release::resolve_latest(&releases, &pointers).cloned())
    }

    async fn has_release(&self, tenant_id: Uuid, workspace_id: Uuid) -> Result<bool, StoreError> {
        use oml_domain::release::ReleaseState;
        let Some(tenant) = self.tenant_existing(tenant_id) else {
            return Ok(false);
        };
        let state = tenant.lock().expect("tenant lock");
        let chain = mem_ancestry(&state, workspace_id);
        Ok(state.releases.values().any(|(r, _)| {
            chain.contains(&r.workspace_id)
                && matches!(r.state, ReleaseState::Published | ReleaseState::Withdrawn)
        }))
    }

    async fn release_gates(
        &self,
        tenant_id: Uuid,
        release_id: Uuid,
    ) -> Result<Vec<oml_domain::release::GateRecord>, StoreError> {
        let Some(tenant) = self.tenant_existing(tenant_id) else {
            return Ok(Vec::new());
        };
        let state = tenant.lock().expect("tenant lock");
        let mut gates = state
            .release_gates
            .get(&release_id)
            .cloned()
            .unwrap_or_default();
        gates.sort_by_key(|g| g.gate);
        Ok(gates)
    }

    async fn test_run(
        &self,
        tenant_id: Uuid,
        run_id: Uuid,
    ) -> Result<Option<crate::types::TestRunRecord>, StoreError> {
        let Some(tenant) = self.tenant_existing(tenant_id) else {
            return Ok(None);
        };
        let state = tenant.lock().expect("tenant lock");
        Ok(state.test_runs.get(&run_id).cloned())
    }

    async fn test_runs_since(
        &self,
        tenant_id: Uuid,
        workspace_id: Uuid,
        since: &EventTime,
        gate: bool,
    ) -> Result<u32, StoreError> {
        let Some(tenant) = self.tenant_existing(tenant_id) else {
            return Ok(0);
        };
        let state = tenant.lock().expect("tenant lock");
        let n = state
            .test_runs
            .values()
            .filter(|r| {
                r.workspace_id == workspace_id
                    && r.gate == gate
                    && r.created_at.unix_micros() >= since.unix_micros()
            })
            .count();
        Ok(u32::try_from(n).unwrap_or(u32::MAX))
    }

    async fn impact_report(
        &self,
        tenant_id: Uuid,
        release_id: Uuid,
        scope_digest: &str,
    ) -> Result<Option<crate::types::ImpactRecord>, StoreError> {
        let Some(tenant) = self.tenant_existing(tenant_id) else {
            return Ok(None);
        };
        let state = tenant.lock().expect("tenant lock");
        Ok(state
            .impact_reports
            .get(&(release_id, scope_digest.to_owned()))
            .cloned())
    }

    async fn gate_lists(
        &self,
        tenant_id: Uuid,
        workspace_id: Option<Uuid>,
    ) -> Result<Vec<crate::types::GateListProposal>, StoreError> {
        let Some(tenant) = self.tenant_existing(tenant_id) else {
            return Ok(Vec::new());
        };
        let state = tenant.lock().expect("tenant lock");
        Ok(state
            .gate_lists
            .iter()
            .filter(|p| workspace_id.is_none_or(|w| p.workspace_id == w))
            .cloned()
            .collect())
    }

    async fn release_pointer(
        &self,
        tenant_id: Uuid,
        workspace_id: Uuid,
    ) -> Result<Option<oml_domain::release::LatestPointer>, StoreError> {
        let Some(tenant) = self.tenant_existing(tenant_id) else {
            return Ok(None);
        };
        let state = tenant.lock().expect("tenant lock");
        Ok(state.release_pointers.get(&workspace_id).cloned())
    }

    async fn pending_transitions(
        &self,
        tenant_id: Uuid,
        workspace_id: Uuid,
    ) -> Result<Vec<TransitionRecord>, StoreError> {
        let Some(tenant) = self.tenant_existing(tenant_id) else {
            return Ok(Vec::new());
        };
        let state = tenant.lock().expect("tenant lock");
        let mut pending: Vec<&(u64, TransitionRecord)> = state
            .transitions
            .values()
            .filter(|(_, row)| {
                row.workspace_id == workspace_id && row.state == TransitionState::Pending
            })
            .collect();
        pending.sort_by_key(|(seq, _)| *seq);
        Ok(pending.into_iter().map(|(_, row)| row.clone()).collect())
    }

    async fn idempotency_get(
        &self,
        scope: &IdempotencyScope,
    ) -> Result<Option<IdempotencyRecord>, StoreError> {
        if self.miss_next_lookup.swap(false, Ordering::SeqCst) {
            return Ok(None);
        }
        let Some(tenant) = self.tenant_existing(scope.tenant_id) else {
            return Ok(None);
        };
        let state = tenant.lock().expect("tenant lock");
        Ok(state
            .idempotency
            .get(&(scope.key_id, scope.workspace_id, scope.idem_key.clone()))
            .cloned())
    }

    async fn idempotency_claim(
        &self,
        scope: &IdempotencyScope,
        request_digest: &str,
        claim_id: Uuid,
    ) -> Result<IdempotencyClaim, StoreError> {
        let state = self.tenant(scope.tenant_id);
        let mut state = state.lock().expect("tenant lock");
        let key = (scope.key_id, scope.workspace_id, scope.idem_key.clone());
        if let Some(record) = state.idempotency.get(&key) {
            return Ok(IdempotencyClaim::Recorded(record.clone()));
        }
        if let Some((digest, _)) = state.idempotency_claims.get(&key) {
            return Ok(IdempotencyClaim::InProgress {
                request_digest: digest.clone(),
            });
        }
        state
            .idempotency_claims
            .insert(key, (request_digest.to_owned(), claim_id));
        Ok(IdempotencyClaim::Claimed)
    }

    async fn idempotency_settle(
        &self,
        put: IdempotencyPut,
        claim_id: Uuid,
    ) -> Result<bool, StoreError> {
        if self.fail_next_settle.swap(false, Ordering::SeqCst) {
            return Err(StoreError::Backend(
                "the connection was lost before the record was written".to_owned(),
            ));
        }
        let state = self.tenant(put.scope.tenant_id);
        let mut state = state.lock().expect("tenant lock");
        let key = (put.scope.key_id, put.scope.workspace_id, put.scope.idem_key);
        if state.idempotency_claims.get(&key)
            != Some(&(put.record.request_digest.clone(), claim_id))
        {
            return Ok(false);
        }
        state.idempotency_claims.remove(&key);
        state.idempotency.insert(key, put.record);
        Ok(true)
    }

    async fn idempotency_release(
        &self,
        scope: &IdempotencyScope,
        claim_id: Uuid,
    ) -> Result<(), StoreError> {
        let state = self.tenant(scope.tenant_id);
        let mut state = state.lock().expect("tenant lock");
        let key = (scope.key_id, scope.workspace_id, scope.idem_key.clone());
        if state
            .idempotency_claims
            .get(&key)
            .is_some_and(|(_, held)| *held == claim_id)
        {
            state.idempotency_claims.remove(&key);
        }
        Ok(())
    }

    async fn brief_edge(
        &self,
        tenant_id: Uuid,
        edge_id: Uuid,
    ) -> Result<Option<BriefEdgeRecord>, StoreError> {
        let Some(tenant) = self.tenant_existing(tenant_id) else {
            return Ok(None);
        };
        let state = tenant.lock().expect("tenant lock");
        Ok(state.brief_edges.get(&edge_id).cloned())
    }

    async fn brief_edges(
        &self,
        tenant_id: Uuid,
        workspace_id: Uuid,
    ) -> Result<Vec<BriefEdgeRecord>, StoreError> {
        let Some(tenant) = self.tenant_existing(tenant_id) else {
            return Ok(Vec::new());
        };
        let state = tenant.lock().expect("tenant lock");
        let mut edges: Vec<BriefEdgeRecord> = state
            .brief_edges
            .values()
            .filter(|e| e.workspace_id == workspace_id)
            .cloned()
            .collect();
        edges.sort_by_key(|e| std::cmp::Reverse((e.created_at.as_str().to_owned(), e.edge_id)));
        Ok(edges)
    }

    async fn pending_brief_edges(
        &self,
        tenant_id: Uuid,
        workspace_ids: &[Uuid],
        ratifier: (Uuid, &str),
        after: Option<(&EventTime, Uuid)>,
        limit: usize,
    ) -> Result<Vec<BriefEdgeRecord>, StoreError> {
        let Some(tenant) = self.tenant_existing(tenant_id) else {
            return Ok(Vec::new());
        };
        let state = tenant.lock().expect("tenant lock");
        let after = after.map(|(at, id)| (at.as_str().to_owned(), id));
        let mut edges: Vec<BriefEdgeRecord> = state
            .brief_edges
            .values()
            .filter(|e| {
                e.state == EdgeState::Pending
                    && workspace_ids.contains(&e.workspace_id)
                    && e.proposer_key_id != ratifier.0
                    && e.proposer_principal != ratifier.1
                    && after
                        .as_ref()
                        .is_none_or(|a| (e.created_at.as_str().to_owned(), e.edge_id) > *a)
            })
            .cloned()
            .collect();
        edges.sort_by_key(|e| (e.created_at.as_str().to_owned(), e.edge_id));
        edges.truncate(limit);
        Ok(edges)
    }

    async fn claim_edge(
        &self,
        tenant_id: Uuid,
        edge_id: Uuid,
    ) -> Result<Option<ClaimEdgeRecord>, StoreError> {
        let Some(tenant) = self.tenant_existing(tenant_id) else {
            return Ok(None);
        };
        let state = tenant.lock().expect("tenant lock");
        Ok(state.claim_edges.get(&edge_id).cloned())
    }

    async fn claim_edges(
        &self,
        tenant_id: Uuid,
        selection: &ClaimEdgeSelection,
        after: Option<&ClaimEdgePosition>,
        limit: usize,
    ) -> Result<Vec<ClaimEdgeRecord>, StoreError> {
        let Some(tenant) = self.tenant_existing(tenant_id) else {
            return Ok(Vec::new());
        };
        let state = tenant.lock().expect("tenant lock");
        let node_of = |id: Uuid| state.memories.get(&id).map(|m| m.workspace_id);
        let in_scope = |id: Uuid| {
            state.memories.get(&id).is_some_and(|m| {
                selection.readable_nodes.contains(&m.workspace_id)
                    && (m.status == MemoryStatus::Promoted
                        || m.author_key_id == selection.reader_key_id
                        || (m.status == MemoryStatus::Held
                            && !m.retirement
                            && m.scan_finding.is_none()
                            && m.scanned_under == selection.current_scanner
                            && selection.held_nodes.contains(&m.workspace_id)))
            })
        };
        let position = |e: &ClaimEdgeRecord| (e.created_at.as_str().to_owned(), e.edge_id);
        let mut edges: Vec<&ClaimEdgeRecord> = state.claim_edges.values().collect();
        edges.sort_by_key(|e| std::cmp::Reverse(position(e)));
        Ok(edges
            .into_iter()
            .filter(|e| {
                after.is_none_or(|p| position(e) < (p.created_at.as_str().to_owned(), p.edge_id))
            })
            .filter(|e| in_scope(e.src_artifact_id) && in_scope(e.dst_artifact_id))
            .filter(|e| {
                selection
                    .artifact_id
                    .is_none_or(|a| e.src_artifact_id == a || e.dst_artifact_id == a)
            })
            .filter(|e| {
                selection.within.as_ref().is_none_or(|within| {
                    [e.src_artifact_id, e.dst_artifact_id]
                        .into_iter()
                        .any(|id| node_of(id).is_some_and(|w| within.contains(&w)))
                })
            })
            .take(limit)
            .cloned()
            .collect())
    }

    async fn ratified_term_edges(
        &self,
        tenant_id: Uuid,
        label: &str,
    ) -> Result<Vec<(String, String)>, StoreError> {
        let Some(tenant) = self.tenant_existing(tenant_id) else {
            return Ok(Vec::new());
        };
        let state = tenant.lock().expect("tenant lock");
        let term_key = |id: Uuid| {
            state
                .memories
                .get(&id)
                .filter(|m| m.kind == MemoryKind::Term)
                .map(|m| m.claim_key.clone())
        };
        let mut edges: Vec<(String, String)> = state
            .claim_edges
            .values()
            .filter(|e| e.state == EdgeState::Ratified && e.label == label)
            .filter_map(|e| Some((term_key(e.src_artifact_id)?, term_key(e.dst_artifact_id)?)))
            .collect();
        edges.sort();
        Ok(edges)
    }
}

impl MemStore {
    /// The tenant's keys `keep` admits, in name order.
    /// The tenant's imports `keep` holds, newest first by `created_at`,
    /// then by id, strictly before `before`, at most `limit`, each with its
    /// position, as the Postgres store reads them.
    fn imports_where(
        &self,
        tenant_id: Uuid,
        before: Option<(&EventTime, Uuid)>,
        limit: usize,
        keep: impl Fn(&crate::types::ImportRecord) -> bool,
    ) -> Vec<crate::types::ImportRecord> {
        let Some(state) = self.tenant_existing(tenant_id) else {
            return Vec::new();
        };
        let state = state.lock().expect("tenant lock");
        let before = before.map(|(at, id)| (at.as_str().to_owned(), id));
        let mut imports: Vec<crate::types::ImportRecord> = state
            .imports
            .values()
            .filter(|i| {
                keep(i)
                    && before
                        .as_ref()
                        .is_none_or(|b| (i.created_at.as_str().to_owned(), i.import_id) < *b)
            })
            .cloned()
            .collect();
        imports.sort_by_key(|i| std::cmp::Reverse((i.created_at.as_str().to_owned(), i.import_id)));
        imports.truncate(limit);
        for import in &mut imports {
            import.position = state
                .import_versions
                .iter()
                .filter(|(id, _)| *id == import.import_id)
                .count() as u64;
        }
        imports
    }

    fn tenant_keys(&self, tenant_id: Uuid, keep: impl Fn(&KeyRecord) -> bool) -> Vec<KeyRecord> {
        let Some(state) = self.tenant_existing(tenant_id) else {
            return Vec::new();
        };
        let state = state.lock().expect("tenant lock");
        let mut keys: Vec<KeyRecord> = state
            .keys
            .values()
            .filter(|k| keep(k))
            .map(|k| served_key(&state, k))
            .collect();
        keys.sort_by(|a, b| a.name.cmp(&b.name));
        keys
    }
}

/// `key` as a read serves it, with `linked_person_disabled` read off its
/// linked user root's person, as the Postgres store reads it with the key
/// (ADR-0085 R7 of 2026-12-03; #587).
fn served_key(state: &TenantState, key: &KeyRecord) -> KeyRecord {
    let linked_person_disabled = key
        .linked_user
        .filter(|_| key.user.is_none())
        .and_then(|root| state.workspaces.get(&root))
        .filter(|w| w.user_root)
        .is_some_and(|w| {
            state
                .web_entries
                .values()
                .any(|e| e.user == w.name && e.disabled_at.is_some())
        });
    KeyRecord {
        linked_person_disabled,
        ..key.clone()
    }
}

/// The user root of the person `key` acts for, as the Postgres store reads
/// it: its user root, its linked root, or the user root named as its
/// session key's person (ADR-0082 d7; ADR-0085 d16).
fn person_root_in(nodes: &BTreeMap<Uuid, WorkspaceRecord>, key: &KeyRecord) -> Option<Uuid> {
    key.user.or(key.linked_user).or_else(|| {
        let user = key.session_user.as_ref()?;
        nodes
            .values()
            .find(|w| w.user_root && &w.name == user)
            .map(|w| w.workspace_id)
    })
}

/// R2 by person over the double's rows: whether `memory`'s author, as
/// recorded at its write, is the person whose user root is `person_root` (the reviewer's)
/// and the row sits outside that root (ADR-0001 d5; ADR-0082 d7). A
/// reviewer acting for no person is never narrowed.
fn same_person_outside_root(
    nodes: &BTreeMap<Uuid, WorkspaceRecord>,
    person_root: Option<Uuid>,
    memory: &MemoryRecord,
) -> bool {
    let Some(root) = person_root else {
        return false;
    };
    // The author's person as recorded at the write, by name (ADR-0085 d16,
    // amended 2026-11-18; #448).
    memory.author_person.as_ref().and_then(|person| {
        nodes
            .values()
            .find(|w| w.user_root && &w.name == person)
            .map(|w| w.workspace_id)
    }) == Some(root)
        && nodes
            .get(&memory.workspace_id)
            .and_then(WorkspaceRecord::user)
            != Some(root)
}

impl WebStore for MemStore {
    async fn web_entry_by_email(
        &self,
        email_hash: &Sha256Hash,
    ) -> Result<Option<WebEntry>, StoreError> {
        Ok(self
            .find_in_tenants(|state| state.web_entries.get(&email_hash.0).cloned())
            .map(|found| found.row))
    }

    async fn removed_admin_act(
        &self,
        email_hash: &Sha256Hash,
    ) -> Result<Option<(Uuid, crate::types::AdminActRecord)>, StoreError> {
        let digest = email_hash.to_prefixed();
        Ok(self
            .find_in_tenants(|state| {
                state
                    .admin_acts
                    .values()
                    .filter(|a| {
                        a.act == oml_domain::admin_act::AdminActKind::RemoveAdmin
                            && a.state == oml_domain::admin_act::AdminActState::Effective
                            && a.target.get("email_digest").and_then(Value::as_str)
                                == Some(digest.as_str())
                    })
                    .max_by_key(|a| a.at.unix_micros())
                    .cloned()
            })
            .map(|found| (found.tenant_id, found.row)))
    }

    async fn web_entries(
        &self,
        tenant_id: Uuid,
        after: Option<&Sha256Hash>,
        limit: usize,
    ) -> Result<Vec<WebEntry>, StoreError> {
        let Some(state) = self.tenant_existing(tenant_id) else {
            return Ok(Vec::new());
        };
        let state = state.lock().expect("tenant lock");
        Ok(state
            .web_entries
            .iter()
            .filter(|(hash, _)| after.is_none_or(|a| **hash > a.0))
            .map(|(_, e)| e.clone())
            .take(limit)
            .collect())
    }

    async fn web_pin(
        &self,
        tenant_id: Uuid,
        email_hash: &Sha256Hash,
        provider: Provider,
        subject: &str,
    ) -> Result<PinOutcome, StoreError> {
        let state = self.tenant(tenant_id);
        let mut state = state.lock().expect("tenant lock");
        let entry = state
            .web_entries
            .get_mut(&email_hash.0)
            .ok_or_else(|| StoreError::Backend("no entry to pin".to_owned()))?;
        let slot = match provider {
            Provider::Google => &mut entry.google_subject,
            Provider::GitHub => &mut entry.github_subject,
        };
        Ok(match slot {
            None => {
                *slot = Some(subject.to_owned());
                PinOutcome::Pinned
            }
            Some(pinned) if pinned == subject => PinOutcome::Matched,
            Some(_) => PinOutcome::Differs,
        })
    }

    async fn web_session_open(
        &self,
        session: WebSessionRecord,
        replaces: Option<Sha256Hash>,
        credentials: Vec<(&'static str, Sha256Hash)>,
    ) -> Result<(), StoreError> {
        if let Some(old) = replaces
            && let Some(found) =
                self.find_in_tenants(|state| state.web_sessions.contains_key(&old.0).then_some(()))
        {
            let state = self.tenant(found.tenant_id);
            state
                .lock()
                .expect("tenant lock")
                .web_sessions
                .remove(&old.0);
        }
        let state = self.tenant(session.tenant_id);
        let mut state = state.lock().expect("tenant lock");
        match state.web_entries.get(&session.email_hash.0) {
            None => {
                return Err(StoreError::Backend(
                    "a session names an entry the tenant does not hold".to_owned(),
                ));
            }
            // A pending entry signs in to nothing (ADR-0045 d2's note of
            // 2026-11-19), as Postgres refuses it.
            Some(entry) if entry.pending => {
                return Err(StoreError::Backend(
                    "web_sessions: the entry waits on its person's acceptance".to_owned(),
                ));
            }
            Some(_) => {}
        }
        for (capacity, digest) in credentials {
            state
                .web_session_credentials
                .insert(digest.0, (session.token_hash.0, capacity.to_owned()));
        }
        state.web_sessions.insert(session.token_hash.0, session);
        Ok(())
    }

    async fn web_session_credential(
        &self,
        credential_hash: &Sha256Hash,
    ) -> Result<Option<(WebSessionRecord, String)>, StoreError> {
        // A credential ends with its session: one whose session row is
        // gone, however it ended, names nothing (ADR-0070 d2).
        Ok(self
            .find_in_tenants(|state| {
                let (token, capacity) = state.web_session_credentials.get(&credential_hash.0)?;
                state
                    .web_sessions
                    .get(token)
                    .map(|s| (s.clone(), capacity.clone()))
            })
            .map(|found| found.row))
    }

    async fn web_session(
        &self,
        token_hash: &Sha256Hash,
    ) -> Result<Option<WebSessionRecord>, StoreError> {
        Ok(self
            .find_in_tenants(|state| state.web_sessions.get(&token_hash.0).cloned())
            .map(|found| found.row))
    }

    async fn web_session_end(
        &self,
        tenant_id: Uuid,
        token_hash: &Sha256Hash,
    ) -> Result<(), StoreError> {
        if let Some(state) = self.tenant_existing(tenant_id) {
            state
                .lock()
                .expect("tenant lock")
                .web_sessions
                .remove(&token_hash.0);
        }
        Ok(())
    }

    async fn web_user_keys(
        &self,
        tenant_id: Uuid,
        user_root: Uuid,
    ) -> Result<Vec<KeyRecord>, StoreError> {
        Ok(self.tenant_keys(tenant_id, |k| k.user == Some(user_root)))
    }

    async fn web_linked_keys(
        &self,
        tenant_id: Uuid,
        user_root: Uuid,
    ) -> Result<Vec<KeyRecord>, StoreError> {
        Ok(self.tenant_keys(tenant_id, |k| {
            k.linked_user == Some(user_root) || k.link_pending == Some(user_root)
        }))
    }

    async fn web_keys_of_issuer_person(
        &self,
        tenant_id: Uuid,
        person: &Name,
    ) -> Result<Vec<KeyRecord>, StoreError> {
        Ok(self.tenant_keys(tenant_id, |k| {
            k.revoked_at.is_none() && k.issuer_person.as_ref() == Some(person)
        }))
    }

    async fn web_unlinked_admin_keys(&self, tenant_id: Uuid) -> Result<Vec<KeyRecord>, StoreError> {
        Ok(self.tenant_keys(tenant_id, |k| {
            k.revoked_at.is_none()
                && k.role == Role::Admin
                && k.credential == Credential::Bearer
                && k.linked_user.is_none()
        }))
    }

    async fn live_admin_keys(&self, tenant_id: Uuid) -> Result<Vec<KeyRecord>, StoreError> {
        Ok(self.tenant_keys(tenant_id, |k| {
            k.revoked_at.is_none() && k.role == Role::Admin
        }))
    }

    async fn live_reading_keys(&self, tenant_id: Uuid) -> Result<Vec<KeyRecord>, StoreError> {
        Ok(self.tenant_keys(tenant_id, |k| {
            k.revoked_at.is_none()
                && k.credential == crate::types::Credential::Bearer
                && k.role != Role::Admin
        }))
    }

    async fn live_keys(&self, tenant_id: Uuid) -> Result<Vec<KeyRecord>, StoreError> {
        Ok(self.tenant_keys(tenant_id, |k| {
            k.revoked_at.is_none() && k.role != Role::Admin
        }))
    }

    async fn live_tip_agent_keys(&self, tenant_id: Uuid) -> Result<Vec<KeyRecord>, StoreError> {
        Ok(self.tenant_keys(tenant_id, |k| {
            k.revoked_at.is_none()
                && k.credential == crate::types::Credential::Bearer
                && k.used_by != oml_domain::UsedBy::Person
                && k.user.is_none()
                && k.role != Role::Admin
                && k.binding.binding == oml_domain::binding::Binding::Tip
        }))
    }

    async fn web_keys_issued_by(
        &self,
        tenant_id: Uuid,
        issuer: Uuid,
    ) -> Result<Vec<KeyRecord>, StoreError> {
        Ok(self.tenant_keys(tenant_id, |k| k.issued_by == Some(issuer)))
    }

    async fn web_pending_links(&self, tenant_id: Uuid) -> Result<Vec<KeyRecord>, StoreError> {
        Ok(self.tenant_keys(tenant_id, |k| {
            k.revoked_at.is_none() && k.link_pending.is_some()
        }))
    }

    async fn web_pending_emails(&self, tenant_id: Uuid) -> Result<Vec<WebEntry>, StoreError> {
        let Some(state) = self.tenant_existing(tenant_id) else {
            return Ok(Vec::new());
        };
        let state = state.lock().expect("tenant lock");
        let mut pending: Vec<WebEntry> = state
            .web_entries
            .values()
            .filter(|e| e.pending)
            .cloned()
            .collect();
        pending.sort_by(|a, b| a.email.as_str().cmp(b.email.as_str()));
        Ok(pending)
    }

    async fn web_session_keys(
        &self,
        tenant_id: Uuid,
        session_user: &Name,
    ) -> Result<Vec<KeyRecord>, StoreError> {
        Ok(self.tenant_keys(tenant_id, |k| k.session_user.as_ref() == Some(session_user)))
    }

    async fn web_queue(&self, tenant_id: Uuid) -> Result<Vec<QueueDepth>, StoreError> {
        let Some(state) = self.tenant_existing(tenant_id) else {
            return Ok(Vec::new());
        };
        let state = state.lock().expect("tenant lock");
        let mut depths: BTreeMap<Uuid, QueueDepth> = BTreeMap::new();
        for m in state
            .memories
            .values()
            .filter(|m| m.status == MemoryStatus::Held)
        {
            let depth = depths.entry(m.workspace_id).or_insert_with(|| QueueDepth {
                workspace_id: m.workspace_id,
                held: 0,
                held_instructions: 0,
                oldest: m.created_at.clone(),
            });
            depth.held += 1;
            if m.kind.class().needs_person() {
                depth.held_instructions += 1;
            }
            if m.created_at.unix_micros() < depth.oldest.unix_micros() {
                depth.oldest = m.created_at.clone();
            }
        }
        Ok(depths.into_values().collect())
    }

    async fn web_admin_search(
        &self,
        tenant_id: Uuid,
        search: &AdminSearch,
    ) -> Result<Vec<MemoryRecord>, StoreError> {
        let Some(state) = self.tenant_existing(tenant_id) else {
            return Ok(Vec::new());
        };
        let state = state.lock().expect("tenant lock");
        let terms = search.query.as_deref().map(words).unwrap_or_default();
        let mut rows: Vec<MemoryRecord> = state
            .memories
            .values()
            .filter(|m| terms.is_subset(&words(&m.body)))
            .filter(|m| {
                search
                    .nodes
                    .as_ref()
                    .is_none_or(|n| n.contains(&m.workspace_id))
            })
            .filter(|m| search.state.is_none_or(|s| AdminState::of(m) == s))
            .filter(|m| {
                search.origin_kinds.is_empty()
                    || m.origin_kind
                        .is_some_and(|k| search.origin_kinds.contains(&k))
            })
            .filter(|m| search.author.is_none_or(|a| m.author_key_id == a))
            .filter(|m| search.kinds.is_empty() || search.kinds.contains(&m.kind))
            .filter(|m| {
                search.after.as_ref().is_none_or(|a| {
                    (m.created_at.unix_micros(), m.memory_id)
                        < (a.created_at.unix_micros(), a.artifact_id)
                })
            })
            .cloned()
            .collect();
        rows.sort_by(|a, b| {
            (b.created_at.unix_micros(), b.memory_id)
                .cmp(&(a.created_at.unix_micros(), a.memory_id))
        });
        rows.truncate(search.limit);
        Ok(rows)
    }

    async fn web_deletion_requests(
        &self,
        tenant_id: Uuid,
    ) -> Result<Vec<crate::types::DeletionRequest>, StoreError> {
        let Some(state) = self.tenant_existing(tenant_id) else {
            return Ok(Vec::new());
        };
        let state = state.lock().expect("tenant lock");
        let mut pending: Vec<crate::types::DeletionRequest> = state
            .deletion_requests
            .iter()
            .filter(|(_, (_, closed))| closed.is_none())
            .map(|(user, (at, _))| crate::types::DeletionRequest {
                user: user.clone(),
                requested_at: at.clone(),
            })
            .collect();
        pending.sort_by_key(|r| r.requested_at.unix_micros());
        Ok(pending)
    }

    async fn web_sessions_sweep(&self, tenant_id: Uuid, at: &EventTime) -> Result<u64, StoreError> {
        let Some(state) = self.tenant_existing(tenant_id) else {
            return Ok(0);
        };
        let mut state = state.lock().expect("tenant lock");
        let before = state.web_sessions.len();
        state
            .web_sessions
            .retain(|_, s| s.expires_at.unix_micros() > at.unix_micros());
        Ok((before - state.web_sessions.len()) as u64)
    }
}

/// A sign-in provider double (ADR-0045 d3, d4): it answers each provider
/// with what the test set, counts the exchanges asked of it, and reaches
/// no network.
#[derive(Debug, Clone, Default)]
pub struct MemSignIn {
    answers: Arc<Mutex<BTreeMap<Provider, Result<ProviderAnswer, ProviderFailure>>>>,
    calls: Arc<AtomicU64>,
    /// The last code and verifier redeemed, for a test to compare.
    last: Arc<Mutex<Option<Redeemed>>>,
}

/// One exchange as the double saw it: the provider, the code, the
/// verifier and the redirect URI.
pub type Redeemed = (Provider, String, String, String);

impl MemSignIn {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// What every exchange with `provider` answers from now on.
    pub fn answer(&self, provider: Provider, answer: Result<ProviderAnswer, ProviderFailure>) {
        self.answers
            .lock()
            .expect("answers lock")
            .insert(provider, answer);
    }

    /// How many exchanges were asked of any provider.
    #[must_use]
    pub fn calls(&self) -> u64 {
        self.calls.load(Ordering::SeqCst)
    }

    /// The provider, code, verifier and redirect URI of the last exchange.
    #[must_use]
    pub fn last(&self) -> Option<Redeemed> {
        self.last.lock().expect("last lock").clone()
    }
}

impl SignInExchange for MemSignIn {
    async fn redeem(
        &self,
        provider: Provider,
        code: &str,
        verifier: &str,
        redirect_uri: &str,
    ) -> Result<ProviderAnswer, ProviderFailure> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        *self.last.lock().expect("last lock") = Some((
            provider,
            code.to_owned(),
            verifier.to_owned(),
            redirect_uri.to_owned(),
        ));
        self.answers
            .lock()
            .expect("answers lock")
            .get(&provider)
            .cloned()
            .unwrap_or(Err(ProviderFailure::Refused("no_answer_set")))
    }
}

impl ConnectionStore for MemStore {
    async fn code_by_hash(
        &self,
        code_hash: &Sha256Hash,
    ) -> Result<Option<TenantRow<ConnectCodeRecord>>, StoreError> {
        Ok(self.find_in_tenants(|state| {
            state
                .connect_codes
                .values()
                .find(|c| c.code_hash == *code_hash)
                .cloned()
        }))
    }

    async fn take_authorization_by_handle(
        &self,
        handle_hash: &Sha256Hash,
    ) -> Result<Option<AuthorizationRecord>, StoreError> {
        let provider = self.tenant(PROVIDER_TENANT);
        let mut provider = provider.lock().expect("tenant lock");
        Ok(provider.authorizations.remove(&handle_hash.0))
    }

    async fn connection_by_auth_code(
        &self,
        auth_code_hash: &Sha256Hash,
    ) -> Result<Option<TenantRow<ConnectionRecord>>, StoreError> {
        Ok(self.find_in_tenants(|state| {
            state
                .connections
                .values()
                .find(|c| c.auth_code_hash == Some(*auth_code_hash))
                .cloned()
        }))
    }

    async fn token_by_hash(
        &self,
        token_hash: &Sha256Hash,
        kind: TokenKind,
    ) -> Result<Option<TenantRow<TokenRecord>>, StoreError> {
        Ok(self.find_in_tenants(|state| {
            state
                .tokens
                .get(&token_hash.0)
                .filter(|t| t.kind == kind)
                .cloned()
        }))
    }

    async fn insert_token_pair(
        &self,
        tenant_id: Uuid,
        connection_id: Uuid,
        tokens: TokenPair,
        at: &EventTime,
    ) -> Result<(), StoreError> {
        let Some(tenant) = self.tenant_existing(tenant_id) else {
            return Err(StoreError::Backend(format!(
                "connection {connection_id} is not an open connection of this tenant"
            )));
        };
        let mut state = tenant.lock().expect("tenant lock");
        if state
            .connections
            .get(&connection_id)
            .is_none_or(|c| c.state != ConnectionState::Open)
        {
            return Err(StoreError::Backend(format!(
                "connection {connection_id} is not an open connection of this tenant"
            )));
        }
        require_free_tokens(&state, &tokens)?;
        insert_tokens(&mut state, connection_id, tokens, at);
        Ok(())
    }

    async fn rotate_refresh<F>(
        &self,
        tenant_id: Uuid,
        token_hash: &Sha256Hash,
        next: TokenPair,
        at: &EventTime,
        decide: F,
    ) -> Result<RefreshOutcome, StoreError>
    where
        F: FnOnce(Option<&RefreshFacts>) -> RefreshDecision + Send,
    {
        let Some(tenant) = self.tenant_existing(tenant_id) else {
            return Ok(RefreshOutcome {
                decision: decide(None),
                facts: None,
            });
        };
        // The tenant's lock stands for the connection's row lock: the
        // facts, the decision and the conditional update are one step.
        let mut state = tenant.lock().expect("tenant lock");
        let facts = state
            .tokens
            .get(&token_hash.0)
            .filter(|t| t.kind == TokenKind::Refresh)
            .and_then(|token| {
                let connection = state.connections.get(&token.connection_id)?;
                let key = state
                    .keys
                    .get(&connection.key_id)
                    .map_or(KeyState::Revoked, |key| key.state_at(at));
                Some(RefreshFacts {
                    connection_id: connection.connection_id,
                    connection: connection.state,
                    client_id: connection.client_id.clone(),
                    resource: connection.resource.clone(),
                    key,
                    rotated: token.rotated_at.is_some(),
                    expired: lapsed(&token.expires_at, at),
                })
            });
        let decision = decide(facts.as_ref());
        if decision == RefreshDecision::Rotate {
            let Some(facts) = facts.as_ref() else {
                return Err(StoreError::Backend(
                    "a refresh decided to rotate a token no row holds".to_owned(),
                ));
            };
            // The conditional update: unrotated and unexpired at `at`.
            let matched = state
                .tokens
                .get(&token_hash.0)
                .is_some_and(|t| t.rotated_at.is_none() && !lapsed(&t.expires_at, at));
            if !matched {
                return Err(StoreError::Backend(
                    "the refresh token moved under its connection's lock".to_owned(),
                ));
            }
            require_free_tokens(&state, &next)?;
            if let Some(token) = state.tokens.get_mut(&token_hash.0) {
                token.rotated_at = Some(at.clone());
            }
            insert_tokens(&mut state, facts.connection_id, next, at);
        }
        Ok(RefreshOutcome { decision, facts })
    }

    async fn sweep_expired(
        &self,
        tenant_id: Uuid,
        at: &EventTime,
    ) -> Result<SweepReport, StoreError> {
        const DAY_MICROS: i64 = 24 * 3_600 * 1_000_000;
        let mut report = SweepReport::default();
        if let Some(tenant) = self.tenant_existing(tenant_id) {
            let mut state = tenant.lock().expect("tenant lock");
            let before = state.connections.len();
            state.connections.retain(|_, c| {
                c.state != ConnectionState::Authorized
                    || c.auth_code_expires_at
                        .as_ref()
                        .is_none_or(|expires| !lapsed(expires, at))
            });
            report.connections_removed = (before - state.connections.len()) as u64;
            let revoked: BTreeSet<Uuid> = state
                .connections
                .values()
                .filter(|c| matches!(c.state, ConnectionState::Revoked(_)))
                .map(|c| c.connection_id)
                .collect();
            let before = state.tokens.len();
            state
                .tokens
                .retain(|_, t| !lapsed(&t.expires_at, at) && !revoked.contains(&t.connection_id));
            report.tokens_removed = (before - state.tokens.len()) as u64;
            for connection in state.connections.values_mut().filter(|c| {
                matches!(c.state, ConnectionState::Revoked(_)) && c.auth_code_hash.is_some()
            }) {
                connection.auth_code_hash = None;
                report.codes_cleared += 1;
            }
        }
        let provider = self.tenant(PROVIDER_TENANT);
        let mut provider = provider.lock().expect("tenant lock");
        let before = provider.authorizations.len();
        provider
            .authorizations
            .retain(|_, a| a.expires_at.unix_micros() + DAY_MICROS > at.unix_micros());
        report.authorizations_removed = (before - provider.authorizations.len()) as u64;
        Ok(report)
    }

    async fn tenant_name(&self, tenant_id: Uuid) -> Result<Option<Name>, StoreError> {
        Ok(self
            .tenant_names
            .lock()
            .expect("tenant names lock")
            .get(&tenant_id)
            .cloned())
    }

    async fn spend_code(
        &self,
        tenant_id: Uuid,
        code_id: Uuid,
        at: &EventTime,
    ) -> Result<bool, StoreError> {
        let Some(tenant) = self.tenant_existing(tenant_id) else {
            return Ok(false);
        };
        let mut state = tenant.lock().expect("tenant lock");
        // The one conditional update two racing entries cannot both pass.
        match state.connect_codes.get_mut(&code_id).filter(|c| {
            c.redeemed_at.is_none() && c.voided_seq.is_none() && !lapsed(&c.expires_at, at)
        }) {
            Some(code) => {
                code.redeemed_at = Some(at.clone());
                Ok(true)
            }
            None => Ok(false),
        }
    }

    async fn connection_connect(
        &self,
        handle_hash: &Sha256Hash,
        grant: ConnectGrant,
    ) -> Result<ConnectOutcome, StoreError> {
        let provider = self.tenant(PROVIDER_TENANT);
        let mut provider = provider.lock().expect("tenant lock");
        let Some(request) = provider.authorizations.get(&handle_hash.0).cloned() else {
            return Ok(ConnectOutcome::NoRequest);
        };
        // The code tenant's lock is taken after the provider tenant's, and
        // no other path holds both; a code under the provider tenant is
        // one the code tenant does not hold.
        let tenant_id = request.code_tenant_id;
        let refused = |why: &str| {
            Err(StoreError::Backend(format!(
                "connection {} {why}",
                grant.connection_id
            )))
        };
        if tenant_id == PROVIDER_TENANT {
            return refused("names a code under the provider tenant");
        }
        let Some(tenant) = self.tenant_existing(tenant_id) else {
            return refused("names a key or code its tenant does not hold");
        };
        let mut state = tenant.lock().expect("tenant lock");
        // Every check before any write, so a refusal changes nothing, as
        // the store's rolled-back transaction does.
        match state.connect_codes.get(&request.code_id) {
            None => return refused("names a key or code its tenant does not hold"),
            Some(code) if code.voided_seq.is_some() => return Ok(ConnectOutcome::CodeVoided),
            Some(_) => {}
        }
        if !state.keys.contains_key(&request.key_id) {
            return refused("names a key or code its tenant does not hold");
        }
        if state.connections.contains_key(&grant.connection_id)
            || state
                .connections
                .values()
                .any(|c| c.code_id == request.code_id)
        {
            return refused("is a second connection of its code");
        }
        let connection = ConnectionRecord {
            connection_id: grant.connection_id,
            key_id: request.key_id,
            code_id: request.code_id,
            client_id: request.client_id.clone(),
            client_kind: request.client_kind,
            client_metadata_digest: request.metadata_digest,
            redirect_uri: request.redirect_uri,
            redirect_uri_sent: request.redirect_uri_sent,
            resource: grant.resource,
            code_challenge: request.code_challenge,
            auth_code_hash: Some(grant.auth_code_hash),
            auth_code_expires_at: Some(grant.auth_code_expires_at),
            auth_code_redeemed_at: None,
            state: ConnectionState::Authorized,
            opened_seq: None,
            revoked_seq: None,
            created_at: grant.at.clone(),
        };
        provider.authorizations.remove(&handle_hash.0);
        if let Some(client) = provider
            .oauth_clients
            .get_mut(&request.client_id)
            .filter(|c| c.connected_at.is_none())
        {
            client.connected_at = Some(grant.at);
        }
        state
            .connections
            .insert(connection.connection_id, connection.clone());
        Ok(ConnectOutcome::Authorized {
            tenant_id,
            connection: Box::new(connection),
        })
    }

    async fn authorization_insert(&self, record: AuthorizationRecord) -> Result<(), StoreError> {
        let provider = self.tenant(PROVIDER_TENANT);
        let mut provider = provider.lock().expect("tenant lock");
        if provider.authorizations.contains_key(&record.handle_hash.0)
            || provider
                .authorizations
                .values()
                .any(|a| a.authorization_id == record.authorization_id)
        {
            return Err(StoreError::Backend(format!(
                "authorization request {} is held already",
                record.authorization_id
            )));
        }
        provider.authorizations.insert(record.handle_hash.0, record);
        Ok(())
    }

    async fn authorization(
        &self,
        handle_hash: &Sha256Hash,
    ) -> Result<Option<AuthorizationRecord>, StoreError> {
        let provider = self.tenant(PROVIDER_TENANT);
        let provider = provider.lock().expect("tenant lock");
        Ok(provider.authorizations.get(&handle_hash.0).cloned())
    }

    async fn oauth_client_insert(&self, record: OAuthClientRecord) -> Result<(), StoreError> {
        let provider = self.tenant(PROVIDER_TENANT);
        let mut provider = provider.lock().expect("tenant lock");
        if provider.oauth_clients.contains_key(&record.client_id) {
            return Err(StoreError::Backend(format!(
                "client {} is held already",
                record.client_id
            )));
        }
        provider
            .oauth_clients
            .insert(record.client_id.clone(), record);
        Ok(())
    }

    async fn oauth_client(&self, client_id: &str) -> Result<Option<OAuthClientRecord>, StoreError> {
        let provider = self.tenant(PROVIDER_TENANT);
        let provider = provider.lock().expect("tenant lock");
        Ok(provider.oauth_clients.get(client_id).cloned())
    }

    async fn upsert_cimd(
        &self,
        document: ClientDescription,
        fetched_at: &EventTime,
        max_age: u64,
    ) -> Result<DocumentCaching, StoreError> {
        let provider = self.tenant(PROVIDER_TENANT);
        let mut provider = provider.lock().expect("tenant lock");
        let clients = &mut provider.oauth_clients;
        let refreshed = |prior: Option<&OAuthClientRecord>| OAuthClientRecord {
            client_id: document.client_id.clone(),
            kind: ClientKind::Cimd,
            client_name: document.client_name.clone(),
            redirect_uris: document.redirect_uris.clone(),
            metadata_digest: document.metadata_digest,
            fetched_at: Some(fetched_at.clone()),
            max_age: Some(cache_lifetime(max_age)),
            last_used_at: Some(fetched_at.clone()),
            connected_at: prior.and_then(|row| row.connected_at.clone()),
            created_at: prior.map_or_else(|| fetched_at.clone(), |row| row.created_at.clone()),
        };
        if let Some(prior) = clients.get(&document.client_id) {
            if prior.kind != ClientKind::Cimd {
                return Err(StoreError::Backend(format!(
                    "client {} is a registration",
                    document.client_id
                )));
            }
            let row = refreshed(Some(prior));
            clients.insert(row.client_id.clone(), row);
            return Ok(DocumentCaching::Cached { evicted: None });
        }
        let cached = clients
            .values()
            .filter(|row| row.kind == ClientKind::Cimd)
            .count();
        let mut evicted = None;
        if cached >= CACHED_DOCUMENTS_MAX as usize {
            // The least recently used unconnected document; a row never
            // used sorts first, as `NULLS FIRST` does, and ties fall to the
            // client id's bytes.
            let Some(victim) = clients
                .values()
                .filter(|row| row.kind == ClientKind::Cimd && row.connected_at.is_none())
                .min_by_key(|row| {
                    (
                        row.last_used_at.as_ref().map(EventTime::unix_micros),
                        row.client_id.clone(),
                    )
                })
                .map(|row| row.client_id.clone())
            else {
                return Ok(DocumentCaching::NotCached);
            };
            clients.remove(&victim);
            evicted = Some(victim);
        }
        let row = refreshed(None);
        clients.insert(row.client_id.clone(), row);
        Ok(DocumentCaching::Cached { evicted })
    }

    async fn touch_cimd(&self, client_id: &str, at: &EventTime) -> Result<bool, StoreError> {
        let provider = self.tenant(PROVIDER_TENANT);
        let mut provider = provider.lock().expect("tenant lock");
        match provider.oauth_clients.get_mut(client_id) {
            Some(row) if row.kind == ClientKind::Cimd => {
                row.last_used_at = Some(at.clone());
                Ok(true)
            }
            _ => Ok(false),
        }
    }

    async fn insert_dcr(
        &self,
        registration: ClientDescription,
        at: &EventTime,
    ) -> Result<(), StoreError> {
        let provider = self.tenant(PROVIDER_TENANT);
        let mut provider = provider.lock().expect("tenant lock");
        let clients = &mut provider.oauth_clients;
        if clients.contains_key(&registration.client_id) {
            return Err(StoreError::Backend(format!(
                "client {} is held already",
                registration.client_id
            )));
        }
        let window_start = at.unix_micros() - i64::from(UNUSED_REGISTRATION_SECONDS) * 1_000_000;
        let unused = clients
            .values()
            .filter(|row| {
                row.kind == ClientKind::Dcr
                    && row.connected_at.is_none()
                    && row.created_at.unix_micros() > window_start
            })
            .count();
        if unused >= UNUSED_REGISTRATIONS_MAX as usize {
            return Err(StoreError::CapReached);
        }
        clients.insert(
            registration.client_id.clone(),
            OAuthClientRecord {
                client_id: registration.client_id,
                kind: ClientKind::Dcr,
                client_name: registration.client_name,
                redirect_uris: registration.redirect_uris,
                metadata_digest: registration.metadata_digest,
                fetched_at: None,
                max_age: None,
                last_used_at: None,
                connected_at: None,
                created_at: at.clone(),
            },
        );
        Ok(())
    }

    async fn remove_unused_dcr(&self, registered_by: &EventTime) -> Result<u64, StoreError> {
        let provider = self.tenant(PROVIDER_TENANT);
        let mut provider = provider.lock().expect("tenant lock");
        let before = provider.oauth_clients.len();
        provider.oauth_clients.retain(|_, row| {
            row.kind != ClientKind::Dcr
                || row.connected_at.is_some()
                || row.created_at.unix_micros() > registered_by.unix_micros()
        });
        Ok((before - provider.oauth_clients.len()) as u64)
    }

    async fn connect_codes(
        &self,
        tenant_id: Uuid,
        key_id: Uuid,
    ) -> Result<Vec<ConnectCodeRecord>, StoreError> {
        let Some(tenant) = self.tenant_existing(tenant_id) else {
            return Ok(Vec::new());
        };
        let state = tenant.lock().expect("tenant lock");
        let mut codes: Vec<ConnectCodeRecord> = state
            .connect_codes
            .values()
            .filter(|c| c.key_id == key_id)
            .cloned()
            .collect();
        codes.sort_by_key(|c| c.issued_seq);
        Ok(codes)
    }

    async fn connections(
        &self,
        tenant_id: Uuid,
        key_id: Uuid,
    ) -> Result<Vec<ConnectionRecord>, StoreError> {
        let Some(tenant) = self.tenant_existing(tenant_id) else {
            return Ok(Vec::new());
        };
        let state = tenant.lock().expect("tenant lock");
        let mut connections: Vec<ConnectionRecord> = state
            .connections
            .values()
            .filter(|c| c.key_id == key_id)
            .cloned()
            .collect();
        connections.sort_by(|a, b| {
            (a.created_at.unix_micros(), a.connection_id)
                .cmp(&(b.created_at.unix_micros(), b.connection_id))
        });
        Ok(connections)
    }

    async fn connection(
        &self,
        tenant_id: Uuid,
        connection_id: Uuid,
    ) -> Result<Option<ConnectionRecord>, StoreError> {
        let Some(tenant) = self.tenant_existing(tenant_id) else {
            return Ok(None);
        };
        let state = tenant.lock().expect("tenant lock");
        Ok(state.connections.get(&connection_id).cloned())
    }
}

// ---------------------------------------------------------------------------
// Signer
// ---------------------------------------------------------------------------

/// A signer over an in-memory Ed25519 key — the lead composition's port
/// double.
#[derive(Debug)]
pub struct MemSigner {
    key: SigningKey,
}

impl MemSigner {
    #[must_use]
    pub fn new(seed: [u8; 32]) -> Self {
        Self {
            key: SigningKey::from_bytes(&seed),
        }
    }
}

impl Signer for MemSigner {
    fn sign(&self, signed_bytes: &[u8]) -> Signature {
        self.key.sign(signed_bytes)
    }

    fn verifying_key(&self) -> VerifyingKey {
        self.key.verifying_key()
    }
}

// ---------------------------------------------------------------------------
// Keyring
// ---------------------------------------------------------------------------

/// Keyring double: "creates" a key from a fixed seed on first load and
/// returns the same key ever after — the load-or-create law.
#[derive(Debug)]
pub struct MemKeyring {
    create_seed: [u8; 32],
    stored: Mutex<Option<[u8; 32]>>,
}

impl MemKeyring {
    #[must_use]
    pub fn new(create_seed: [u8; 32]) -> Self {
        Self {
            create_seed,
            stored: Mutex::new(None),
        }
    }
}

impl KeyringStore for MemKeyring {
    async fn load_or_create(&self) -> Result<SigningKey, KeyringError> {
        let mut stored = self.stored.lock().expect("keyring lock");
        let seed = *stored.get_or_insert(self.create_seed);
        Ok(SigningKey::from_bytes(&seed))
    }
}

// ---------------------------------------------------------------------------
// Client documents and handle sealing (ADR-0031 d5, d9)
// ---------------------------------------------------------------------------

/// What a document fetch answers for one URL: its body and `max-age`, or
/// the failure.
type Served = Result<(Vec<u8>, u64), DocumentFetchFailure>;

/// Client ID metadata documents served from memory by URL, counting every
/// fetch; a URL it does not serve fails as an unreachable host would. A
/// clone is another handle on the same documents.
#[derive(Debug, Default, Clone)]
pub struct MemDocuments {
    served: Arc<Mutex<BTreeMap<String, Served>>>,
    fetches: Arc<AtomicUsize>,
}

impl MemDocuments {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Answers every later fetch of `url` with `answer`.
    pub fn serve(&self, url: &str, answer: Served) {
        self.served
            .lock()
            .expect("documents lock")
            .insert(url.to_owned(), answer);
    }

    /// How many fetches were made, of any URL.
    #[must_use]
    pub fn fetches(&self) -> usize {
        self.fetches.load(Ordering::SeqCst)
    }
}

impl ClientDocumentFetcher for MemDocuments {
    async fn fetch(&self, url: &str) -> Result<FetchedDocument, DocumentFetchFailure> {
        self.fetches.fetch_add(1, Ordering::SeqCst);
        let served = self
            .served
            .lock()
            .expect("documents lock")
            .get(url)
            .cloned();
        let (body, max_age) = served.unwrap_or(Err(DocumentFetchFailure::Failed))?;
        Ok(FetchedDocument { body, max_age })
    }
}

/// A sealer that seals nothing: the handle is the plaintext in lower-case
/// hex, so a use-case test can read what a handle carries. It is a test
/// double only: the lead's sealer is an AEAD (ADR-0031 d9).
#[derive(Debug, Default, Clone, Copy)]
pub struct PlainSealer;

impl HandleSealer for PlainSealer {
    fn seal(&self, plaintext: &[u8]) -> String {
        plaintext.iter().map(|b| format!("{b:02x}")).collect()
    }

    fn open(&self, handle: &str) -> Option<Vec<u8>> {
        if !handle.len().is_multiple_of(2) || !handle.is_ascii() {
            return None;
        }
        (0..handle.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&handle[i..i + 2], 16).ok())
            .collect()
    }
}

// ---------------------------------------------------------------------------
// Clock and id generator
// ---------------------------------------------------------------------------

/// Deterministic clock: a fixed date from noon, one microsecond per call.
/// A clone is another handle on the same clock, so a test that hands one
/// to an `App` can move that app's time forward with the other.
#[derive(Debug, Default, Clone)]
pub struct FixedClock {
    ticks: Arc<AtomicU64>,
}

impl FixedClock {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Moves the clock `secs` seconds forward, on every handle: an expiry
    /// reached without waiting for it.
    pub fn advance(&self, secs: u64) {
        self.ticks.fetch_add(secs * 1_000_000, Ordering::SeqCst);
    }
}

/// The time a [`FixedClock`] starts at, and the time a [`MemStore`]'s
/// authentication table counts as installed unless a test sets another.
pub const FIXED_CLOCK_START: &str = "2026-10-29T12:00:00.000000Z";

impl Clock for FixedClock {
    fn now(&self) -> EventTime {
        let n = self.ticks.fetch_add(1, Ordering::SeqCst);
        // Past its first day the clock reads on into the next ones, so a
        // test can wait out a seven-day rule (ADR-0097 d11, d23).
        let noon = EventTime::parse(FIXED_CLOCK_START)
            .expect("the fixed clock's start")
            .unix_micros();
        EventTime::from_unix_micros(noon + i64::try_from(n).expect("a test's ticks"))
            .expect("the fixed clock reads a time the fixed-width form writes")
    }
}

/// Deterministic id generator: counting UUIDs and counting 256-bit secrets.
/// Each generator after a process's first salts its ids' high 64 bits and
/// its secrets with its own number, so two apps a test builds over one
/// store never mint one id or one key value twice, however their counts
/// line up; within one generator the ids count up from 1.
#[derive(Debug)]
pub struct SeqIdGen {
    next: AtomicU64,
    salt: u64,
}

impl Default for SeqIdGen {
    fn default() -> Self {
        static GENERATORS: AtomicU64 = AtomicU64::new(0);
        Self {
            next: AtomicU64::new(0),
            salt: GENERATORS.fetch_add(1, Ordering::SeqCst),
        }
    }
}

impl SeqIdGen {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }
}

impl IdGen for SeqIdGen {
    fn new_id(&self) -> Uuid {
        Uuid::from_u128(
            (u128::from(self.salt) << 64)
                | (u128::from(self.next.fetch_add(1, Ordering::SeqCst)) + 1),
        )
    }

    fn new_secret(&self) -> [u8; 32] {
        let n = self.next.fetch_add(1, Ordering::SeqCst) + 1;
        let mut secret = [0_u8; 32];
        secret[..8].copy_from_slice(&self.salt.to_be_bytes());
        secret[24..].copy_from_slice(&n.to_be_bytes());
        secret
    }
}

/// A commit parked after it applied, until [`CommitPark::open`]: built on
/// the standard library alone, as the doubles take no runtime.
#[derive(Debug, Clone, Default)]
pub struct CommitPark(Arc<ParkState>);

#[derive(Debug, Default)]
struct ParkState {
    reached: AtomicBool,
    open: AtomicBool,
    waker: Mutex<Option<std::task::Waker>>,
}

impl CommitPark {
    /// Whether a commit has applied and parked here.
    #[must_use]
    pub fn reached(&self) -> bool {
        self.0.reached.load(Ordering::SeqCst)
    }

    /// Lets the parked commit return.
    pub fn open(&self) {
        self.0.open.store(true, Ordering::SeqCst);
        if let Some(waker) = self.0.waker.lock().expect("waker lock").take() {
            waker.wake();
        }
    }

    async fn wait(&self) {
        self.0.reached.store(true, Ordering::SeqCst);
        std::future::poll_fn(|cx| {
            if self.0.open.load(Ordering::SeqCst) {
                return std::task::Poll::Ready(());
            }
            *self.0.waker.lock().expect("waker lock") = Some(cx.waker().clone());
            if self.0.open.load(Ordering::SeqCst) {
                std::task::Poll::Ready(())
            } else {
                std::task::Poll::Pending
            }
        })
        .await;
    }
}

// ---------------------------------------------------------------------------
// Scanner
// ---------------------------------------------------------------------------

/// Deterministic marker scanner: substring rules standing in for the rule
/// set (admission.md: the scan is rules, not a model). No promoting arm
/// exists — the type refuses one.
#[derive(Debug, Clone)]
pub struct MarkerScanner {
    pub veto_marker: String,
    pub hold_marker: String,
}

impl Default for MarkerScanner {
    fn default() -> Self {
        Self {
            veto_marker: "-----BEGIN".to_owned(),
            hold_marker: "[needs-person]".to_owned(),
        }
    }
}

impl Scanner for MarkerScanner {
    fn scan(&self, envelope: &AdmissionEnvelope<'_>) -> ScanOutcome {
        if envelope.body.contains(&self.veto_marker) {
            ScanOutcome::Veto(format!(
                "secret.private_key: body matches {:?}",
                self.veto_marker
            ))
        } else if envelope.body.contains(&self.hold_marker) {
            ScanOutcome::Hold(format!(
                "marker finding: body matches {:?}",
                self.hold_marker
            ))
        } else {
            ScanOutcome::Pass
        }
    }
}

/// The reranker double (ADR-0053 d10): by default a passage's relevance is
/// the share of the query's distinct words it holds, lower-cased
/// ([`FakeReranker::relevance`]), so a test can predict the order without a
/// model; [`FakeReranker::scoring`] takes another function. It records every
/// call's passages, so a test can assert what the core handed it. Armed
/// with [`FakeReranker::failing`] it answers that error instead.
#[derive(Debug)]
pub struct FakeReranker {
    relevance: fn(&str, &str) -> f32,
    fail: Option<crate::ports::RerankError>,
    seen: Mutex<Vec<Vec<String>>>,
}

impl Default for FakeReranker {
    fn default() -> Self {
        Self::scoring(Self::relevance)
    }
}

impl FakeReranker {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// The double whose relevance of a passage to a query is `relevance`.
    #[must_use]
    pub fn scoring(relevance: fn(&str, &str) -> f32) -> Self {
        Self {
            relevance,
            fail: None,
            seen: Mutex::default(),
        }
    }

    /// The double that answers every call with `error`.
    #[must_use]
    pub fn failing(error: crate::ports::RerankError) -> Self {
        Self {
            fail: Some(error),
            ..Self::default()
        }
    }

    /// Every call's passages, in call order.
    #[must_use]
    pub fn seen(&self) -> Vec<Vec<String>> {
        self.seen.lock().expect("seen lock").clone()
    }

    /// The double's relevance of `passage` to `query`.
    #[must_use]
    pub fn relevance(query: &str, passage: &str) -> f32 {
        let words = |t: &str| -> BTreeSet<String> {
            t.split(|c: char| !c.is_alphanumeric())
                .filter(|w| !w.is_empty())
                .map(str::to_lowercase)
                .collect()
        };
        let q = words(query);
        if q.is_empty() {
            return 0.0;
        }
        let p = words(passage);
        let held = q.intersection(&p).count();
        #[allow(clippy::cast_precision_loss, reason = "word counts are small")]
        let share = held as f32 / q.len() as f32;
        share
    }
}

impl crate::ports::Reranker for FakeReranker {
    fn model(&self) -> &str {
        "fake-word-share"
    }

    fn score(&self, query: String, passages: Vec<String>) -> crate::ports::RerankFuture<'_> {
        Box::pin(async move {
            self.seen.lock().expect("seen lock").push(passages.clone());
            if let Some(error) = &self.fail {
                return Err(error.clone());
            }
            Ok(passages
                .iter()
                .map(|p| (self.relevance)(&query, p))
                .collect())
        })
    }
}

/// The sparse encoder double (ADR-0052 d16): deterministic and model free,
/// so the laws can predict a list. A word's token is a hash of its
/// lower-cased letters; a query weighs each distinct word a quarter of its
/// length; a document weighs each distinct word by how often it says it,
/// and adds, for a word ending in `s`, the word without it at 0.5 as an
/// expansion its text does not hold, unless it does.
#[derive(Debug, Default)]
pub struct FakeSparseEncoder {
    fail: Option<String>,
    poison: Option<String>,
}

impl FakeSparseEncoder {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// The double whose document encodes all fail with `reason`.
    #[must_use]
    pub fn failing(reason: &str) -> Self {
        Self {
            fail: Some(reason.to_owned()),
            poison: None,
        }
    }

    /// The double that fails only a text holding `word`, as a model fails
    /// on one bad claim (ADR-0052 d15).
    #[must_use]
    pub fn failing_on(word: &str) -> Self {
        Self {
            fail: None,
            poison: Some(word.to_owned()),
        }
    }

    fn words(text: &str) -> Vec<String> {
        text.split(|c: char| !c.is_alphanumeric())
            .filter(|w| !w.is_empty())
            .map(str::to_lowercase)
            .collect()
    }

    /// The double's token id of `word`: FNV-1a, folded into the model's
    /// vocabulary range.
    #[must_use]
    pub fn token(word: &str) -> u32 {
        let mut h: u32 = 0x811c_9dc5;
        for b in word.bytes() {
            h ^= u32::from(b);
            h = h.wrapping_mul(0x0100_0193);
        }
        h % 30_522
    }

    /// The double's postings of `text`, sorted by token.
    #[must_use]
    pub fn document(text: &str) -> Vec<crate::search::SparsePosting> {
        let words = Self::words(text);
        let mut by: BTreeMap<u32, (f32, bool)> = BTreeMap::new();
        for w in &words {
            by.entry(Self::token(w)).or_insert((0.0, true)).0 += 1.0;
        }
        for w in &words {
            if let Some(stem) = w.strip_suffix('s').filter(|s| !s.is_empty()) {
                by.entry(Self::token(stem)).or_insert((0.5, false));
            }
        }
        by.into_iter()
            .map(
                |(token_id, (weight, in_text))| crate::search::SparsePosting {
                    token_id,
                    weight,
                    in_text,
                },
            )
            .collect()
    }
}

impl crate::ports::SparseEncoder for FakeSparseEncoder {
    fn model(&self) -> &str {
        "fake-word-hash"
    }

    fn encode_query(&self, query: &str) -> Vec<crate::search::SparseTerm> {
        let mut seen = BTreeSet::new();
        let mut terms: Vec<crate::search::SparseTerm> = Self::words(query)
            .into_iter()
            .filter(|w| seen.insert(w.clone()))
            .map(|w| {
                #[allow(clippy::cast_precision_loss, reason = "words are short")]
                let weight = w.chars().count() as f32 / 4.0;
                crate::search::SparseTerm {
                    token_id: Self::token(&w),
                    weight,
                    piece: w,
                }
            })
            .collect();
        terms.sort_by_key(|t| t.token_id);
        terms.dedup_by_key(|t| t.token_id);
        terms
    }

    fn encode_documents(&self, texts: Vec<String>) -> crate::ports::SparseFuture<'_> {
        Box::pin(async move {
            if let Some(reason) = &self.fail {
                return Err(reason.clone());
            }
            Ok(texts
                .iter()
                .map(|t| match &self.poison {
                    Some(word) if Self::words(t).contains(word) => {
                        Err(format!("the model failed on a claim saying {word}"))
                    }
                    _ => Ok(Self::document(t)),
                })
                .collect())
        })
    }
}

/// Whether the entry `hash` names is an admin's and no other entry of the
/// tenant is (ADR-0045 d10).
fn last_admin(entries: &BTreeMap<[u8; 32], WebEntry>, hash: &Sha256Hash) -> bool {
    // Live admin persons: an unpending, undisabled entry with the flag; a
    // disabled entry counts for no one (ADR-0097 d25, the build notes).
    let live = |e: &WebEntry| e.admin && !e.pending && e.disabled_at.is_none();
    entries.get(&hash.0).is_some_and(live) && !entries.iter().any(|(h, e)| live(e) && h != &hash.0)
}

/// Whether disabling `user` leaves the tenant no live admin person
/// (ADR-0097 d25).
fn last_admin_person(entries: &BTreeMap<[u8; 32], WebEntry>, user: &Name) -> bool {
    let live = |e: &WebEntry| e.admin && !e.pending && e.disabled_at.is_none();
    entries.values().any(|e| live(e) && &e.user == user)
        && !entries.values().any(|e| live(e) && &e.user != user)
}

/// An object store in memory (ADR-0004 d3, as amended 2026-11-17): what an
/// upload's parts are, and a switch that fails the next calls, so a law can
/// hold what a failing store leaves behind.
#[derive(Default)]
pub struct MemObjects {
    objects: Mutex<BTreeMap<String, Vec<u8>>>,
    fail: AtomicBool,
}

impl MemObjects {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Every call fails while `fail` holds.
    pub fn set_failing(&self, fail: bool) {
        self.fail.store(fail, Ordering::SeqCst);
    }

    /// The names stored, in order.
    #[must_use]
    pub fn names(&self) -> Vec<String> {
        self.objects
            .lock()
            .expect("objects lock")
            .keys()
            .cloned()
            .collect()
    }

    /// The stored bytes under `name`, as the store holds them.
    #[must_use]
    pub fn raw(&self, name: &str) -> Option<Vec<u8>> {
        self.objects
            .lock()
            .expect("objects lock")
            .get(name)
            .cloned()
    }

    /// Removes the object under `name`, as a store that lost it would.
    pub fn forget(&self, name: &str) {
        self.objects.lock().expect("objects lock").remove(name);
    }

    fn check(&self) -> Result<(), String> {
        if self.fail.load(Ordering::SeqCst) {
            Err("the in-memory object store is set to fail".to_owned())
        } else {
            Ok(())
        }
    }
}

impl crate::ports::ObjectStore for MemObjects {
    fn put<'a>(&'a self, name: &'a str, bytes: Vec<u8>) -> crate::ports::ObjectFuture<'a, ()> {
        Box::pin(async move {
            self.check()?;
            self.objects
                .lock()
                .expect("objects lock")
                .insert(name.to_owned(), bytes);
            Ok(())
        })
    }

    fn get<'a>(&'a self, name: &'a str) -> crate::ports::ObjectFuture<'a, Option<Vec<u8>>> {
        Box::pin(async move {
            self.check()?;
            Ok(self.raw(name))
        })
    }

    fn delete_prefix<'a>(&'a self, prefix: &'a str) -> crate::ports::ObjectFuture<'a, ()> {
        Box::pin(async move {
            self.check()?;
            self.objects
                .lock()
                .expect("objects lock")
                .retain(|name, _| !name.starts_with(prefix));
            Ok(())
        })
    }

    fn stored_bytes<'a>(&'a self, prefix: &'a str) -> crate::ports::ObjectFuture<'a, u64> {
        Box::pin(async move {
            self.check()?;
            Ok(self
                .objects
                .lock()
                .expect("objects lock")
                .iter()
                .filter(|(name, _)| name.starts_with(prefix))
                .map(|(_, bytes)| bytes.len() as u64)
                .sum())
        })
    }
}

/// Settles `superseded`, naming `by`, the unconfirmed `release_repoint` fix
/// whose re-point an act ended: a later re-point, or a withdrawal of the
/// release it pointed at (ADR-0089 A6; review finding write-4).
fn settle_ended_repoint(state: &mut TenantState, fix_id: Uuid, by: Uuid, at: &EventTime) {
    if let Some(f) = state
        .fixes
        .get_mut(&fix_id)
        .filter(|f| f.state == crate::types::FixState::Unconfirmed)
    {
        f.state = crate::types::FixState::Superseded;
        f.superseded_by = Some(by);
        f.settled_at = Some(at.clone());
    }
}
