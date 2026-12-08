//! `oml-transport-http` — the two-ring HTTP transport (workspace-plan.md:
//! transports depend on `oml-app` only). Paths, field spellings and status
//! codes follow docs/api/openapi.yaml; every refusal is a typed code from
//! docs/api/errors.md, attached here at the edge and nowhere else
//! (errors.md "Implementation mapping").
//!
//! The PoC slice: submit / list / get / recall / supersede on `/v1`; review next,
//! verdicts, key issuance, the key read, global per-key denials, workspace
//! creation, the workspace read, a workspace's crew, the crew records, the
//! events tail and the bootstrap claim on `/v2`; `/healthz` and `/readyz`
//! unversioned and unauthenticated (http-api.md "Health"); `/mcp`, the agent
//! plugin's stateless facade over those rings ([`mcp`]).
//!
//! Every value that names a workspace, crew or key — a header, a path or
//! query parameter, a body field — is classified here, at parse, as an id or
//! a name, and refused when it is neither; the app resolves a name after the
//! verb ceiling (http-api.md "Names and ids"; ADR-0026 d3, d4).

#![forbid(unsafe_code)]

mod admin_acts;
mod console;
pub mod error;
mod export_policy;
mod exports;
mod federation;
mod fixes;
mod gates;
mod imports;
pub mod journal_key;
mod json_members;
pub mod mcp;
mod metering;
pub mod oauth;
pub mod operator;
mod public;
mod releases;
mod rescan;
mod search;
pub mod session;
pub mod time;
pub mod traffic;
mod uploads;
mod usage;
pub mod web;

use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};

use axum::Router;
use axum::body::{Body, Bytes};
use axum::extract::rejection::QueryRejection;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, HeaderName, HeaderValue, StatusCode, header};
use axum::response::Response;
use axum::routing::{MethodRouter, delete, get, post, put};
use serde::Deserialize;
use serde_json::{Value, json};
use uuid::Uuid;

use oml_app::App;
use oml_app::app::{Caller, PersonAsk};
use oml_app::domain::EventTime;
use oml_app::domain::access::Covers;
use oml_app::domain::anchor::{self as anchor_grammar, Anchor, CheckResult};
use oml_app::domain::budget::{Budget, COUNTER_ID, budget_tokens};
use oml_app::domain::claim_kinds::TestShape;
use oml_app::domain::guardrail::{Effect, GuardrailScope, Severity};
use oml_app::domain::in_progress::{KeyProfile, WorkspaceMode};
use oml_app::domain::jcs::MAX_CHAIN_INTEGER;
use oml_app::domain::name::{Name, Reference};
use oml_app::domain::oauth::ConnectionState;
use oml_app::domain::origin::{self as origin_grammar, OriginKind};
use oml_app::domain::valid_time::{ValidEnd, fixed_width};
use oml_app::domain::{MemoryKind, MemoryStatus, Role, UsedBy, WorkspaceStatus, nfc};
use oml_app::ports::{
    ClientDocumentFetcher, Clock, ConnectionStore, HandleSealer, IdGen, JournalStore, Scanner,
    Signer, StoreError, WebStore,
};
use oml_app::search::MatchMode;
use oml_app::types::{
    AnchorFilter, AppError, Bearer, BootstrapPerson, BootstrapRequest, BriefEdgeView,
    ClaimEdgeProposal, ClaimEdgeQuery, ConnectCodeIssued, ConnectionRecord, CrewCreateRequest,
    CrewRecord, CrewUpdate, EdgeRatification, GrantRecord, GrantRequest, GuardrailRequest,
    GuardrailSet, IssueKeyRequest, IssuedKey, KeyDetail, KeyLimitsChange, KeyRecord, KindFields,
    ListRequest, MemoryRecord, NamedServe, OnSimilar, ProposeBriefEdge, ProposeClaimEdge,
    RecallRequest, ServedMemory, SimilarItem, SkillRequest, SkillSet, SourceCheck,
    SourceCheckRequest, StateClause, SubmitRequest, SubmitVerb, SupersedeRequest, TailedEvent,
    Verdict, VerdictRequest, Whoami, WithdrawRequest, WorkspaceInfo, WorkspaceRecord,
};
use oml_app::types::{
    BulkItem, BulkVerdictRequest, HELD_PAGE_DEFAULT, HeldListingRequest, HeldPage, ReviewLane,
};
use oml_app::types::{NewWorkspace, Preview, PreviewRequest};

use crate::error::{ApiError, ErrorContext, map_app_error};
use crate::time::{parse_date_time, system_event_time, system_event_time_plus};
use crate::traffic::Rid;

/// How many times a write retries after a chain-head conflict before giving
/// up — the concurrent-submitter shape the oml-pg phase prescribed: re-read
/// the head (the app does, per call) and try again.
pub const CHAIN_RETRIES: usize = 16;

/// Every HTTP operation the router serves, as `(METHOD, path)` in
/// docs/api/openapi.yaml's spelling: the served contract declares exactly
/// these (ADR-0039 d9), and [`ApiState::into_router`] routes exactly these.
/// `/mcp`, whose contract is docs/api/mcp-tools.json, is not among them.
pub const ROUTES: &[(&str, &str)] = &[
    ("GET", "/healthz"),
    ("GET", "/readyz"),
    ("POST", "/v1/memories"),
    ("GET", "/v1/memories"),
    ("POST", "/v1/memories/recall"),
    ("POST", "/v1/memories/preview"),
    ("GET", "/v1/memories/{artifact_id}"),
    ("POST", "/v1/memories/{artifact_id}/supersede"),
    ("POST", "/v1/memories/{artifact_id}/source-check"),
    ("POST", "/v1/memories/{artifact_id}/withdraw"),
    ("GET", "/v1/guardrails"),
    ("GET", "/v1/skills"),
    ("GET", "/v1/account/usage"),
    ("POST", "/v2/review/next"),
    ("POST", "/v2/review/verdicts"),
    ("GET", "/v2/review/held"),
    ("POST", "/v2/review/verdicts/bulk"),
    ("GET", "/v2/review/queue"),
    ("GET", "/v2/todo/counts"),
    ("GET", "/v2/review/briefs"),
    ("GET", "/v2/admin/todo/counts"),
    ("GET", "/v2/keys"),
    ("POST", "/v2/keys"),
    ("GET", "/v2/keys/{key}"),
    ("POST", "/v2/keys/{key}/denials"),
    ("POST", "/v2/keys/{key}/limits"),
    ("POST", "/v2/keys/{key}/binding"),
    ("POST", "/v2/keys/{key}/rotate"),
    ("POST", "/v2/keys/{key}/revoke"),
    ("POST", "/v2/keys/self/link"),
    ("POST", "/v2/keys/self/convert"),
    ("POST", "/v2/keys/{key}/link"),
    ("POST", "/v2/keys/{key}/unlink"),
    ("POST", "/v2/keys/{key}/accept_link"),
    ("POST", "/v2/keys/{key}/connect-codes"),
    ("POST", "/v2/keys/{key}/connections/{connection_id}/revoke"),
    ("GET", "/v2/whoami"),
    ("POST", "/v2/crews"),
    ("GET", "/v2/crews"),
    ("GET", "/v2/crews/{crew}"),
    ("POST", "/v2/crews/{crew}/update"),
    ("POST", "/v2/workspaces"),
    ("GET", "/v2/workspaces/{workspace}"),
    ("GET", "/v2/workspaces/{workspace}/tree"),
    ("GET", "/v2/workspaces/{workspace}/offers"),
    ("POST", "/v2/workspaces/{workspace}/crew"),
    ("POST", "/v2/workspaces/{workspace}/mode"),
    ("POST", "/v2/workspaces/{workspace}/federation"),
    ("POST", "/v2/workspaces/{workspace}/public"),
    ("POST", "/v2/workspaces/{workspace}/exports"),
    ("POST", "/v2/workspaces/{workspace}/export-allowance"),
    ("POST", "/v2/workspaces/{workspace}/releases"),
    ("GET", "/v2/workspaces/{workspace}/releases"),
    ("GET", "/v2/workspaces/{workspace}/releases/{release}"),
    (
        "POST",
        "/v2/workspaces/{workspace}/releases/{release}/ratify",
    ),
    (
        "POST",
        "/v2/workspaces/{workspace}/releases/{release}/withdraw",
    ),
    (
        "POST",
        "/v2/workspaces/{workspace}/releases/{release}/acknowledge",
    ),
    (
        "POST",
        "/v2/workspaces/{workspace}/releases/{release}/gates/{gate}/override",
    ),
    ("GET", "/v2/workspaces/{workspace}/consumers"),
    ("POST", "/v2/workspaces/{workspace}/restore"),
    ("POST", "/v2/workspaces/{workspace}/test-runs"),
    ("GET", "/v2/workspaces/{workspace}/test-runs/{run}"),
    ("GET", "/v2/workspaces/{workspace}/impact"),
    ("GET", "/v2/workspaces/{workspace}/gates"),
    ("POST", "/v2/workspaces/{workspace}/gates"),
    ("POST", "/v2/workspaces/{workspace}/gates/{proposal}/ratify"),
    (
        "POST",
        "/v2/workspaces/{workspace}/gates/{proposal}/withdraw",
    ),
    ("POST", "/v2/workspaces/{workspace}/gates/{proposal}/reject"),
    ("GET", "/v2/review/gates"),
    ("POST", "/v2/workspaces/{workspace}/transitions"),
    (
        "POST",
        "/v2/workspaces/{workspace}/transitions/{transition_id}/ratify",
    ),
    (
        "POST",
        "/v2/workspaces/{workspace}/transitions/{transition_id}/withdraw",
    ),
    (
        "POST",
        "/v2/workspaces/{workspace}/transitions/{transition_id}/reject",
    ),
    ("GET", "/v2/edges"),
    ("POST", "/v2/edges"),
    ("POST", "/v2/edges/{edge_id}/ratify"),
    ("GET", "/v2/events"),
    ("POST", "/v2/bootstrap/claim"),
    ("GET", "/v2/web/emails"),
    ("GET", "/v2/web/users"),
    ("POST", "/v2/web/emails"),
    ("POST", "/v2/web/emails/remove"),
    ("POST", "/v2/web/emails/accept"),
    ("POST", "/v2/web/emails/decline"),
    ("POST", "/v2/web/users/{user}/capacities"),
    ("POST", "/v2/web/users/{user}/quota"),
    ("POST", "/v2/web/users/{user}/disable"),
    ("POST", "/v2/web/users/{user}/deletion/close"),
    ("POST", "/v2/web/users/{user}/relink-keys"),
    ("POST", "/v2/web/users/{user}/enable"),
    ("POST", "/v2/web/session/end"),
    ("GET", "/v2/web/export"),
    ("GET", "/v2/web/admin-reads"),
    ("GET", "/v2/web/notices"),
    ("POST", "/v2/web/notices/{notice}/dismiss"),
    ("POST", "/v2/web/notices/{notice}/keys/{key}/keep"),
    ("POST", "/v2/web/notices/{notice}/keep"),
    ("POST", "/v2/web/deletion-requests"),
    ("POST", "/v2/admin/memories/search"),
    ("GET", "/v2/admin/memories/{artifact_id}"),
    ("POST", "/v2/admin/investigations"),
    ("GET", "/v2/admin/investigations"),
    ("POST", "/v2/admin/investigations/{investigation_id}/close"),
    ("POST", "/v2/admin/fixes"),
    ("GET", "/v2/admin/fixes"),
    ("GET", "/v2/admin/releases"),
    ("GET", "/v2/admin/imports"),
    ("GET", "/v2/admin/releases/{release}"),
    ("GET", "/v2/admin/acts"),
    ("POST", "/v2/admin/acts/{act}/confirm"),
    ("POST", "/v2/admin/acts/{act}/decline"),
    ("POST", "/v2/admin/acts/{act}/accept"),
    ("POST", "/v2/admin/acts/{act}/contest"),
    ("POST", "/v2/admin/acts/{act}/settle"),
    ("POST", "/v2/operator/tenants/{tenant}/acts/{act}/settle"),
    ("POST", "/v2/operator/tenants/{tenant}/recover"),
    ("POST", "/v2/operator/journal-key/verify"),
    ("GET", "/v2/operator/journal-key/verify/{run_id}"),
    ("GET", "/v2/operator/journal-key"),
    ("GET", "/v2/review/fixes"),
    ("GET", "/v2/review/releases"),
    ("GET", "/v2/review/withdrawals"),
    ("POST", "/v2/review/fixes/{fix_id}/confirm"),
    ("POST", "/v2/review/fixes/{fix_id}/revert"),
    ("GET", "/v2/admin/rescan"),
    ("POST", "/v2/admin/rescan"),
    ("GET", "/v2/admin/accounts/{account}/usage"),
    ("PUT", "/v2/admin/accounts/{account}/profile"),
    ("DELETE", "/v2/admin/accounts/{account}/profile"),
    ("POST", "/v2/uploads"),
    ("PUT", "/v2/uploads/{upload_id}/parts/{part}"),
    ("GET", "/v2/uploads/{upload_id}"),
    ("POST", "/v2/uploads/{upload_id}/complete"),
    ("DELETE", "/v2/uploads/{upload_id}"),
    ("POST", "/v2/imports"),
    ("GET", "/v2/imports"),
    ("GET", "/v2/imports/{import_id}"),
    ("GET", "/v2/admin/usage"),
    ("GET", "/v2/admin/usage/drift"),
    ("GET", "/v2/search"),
    ("POST", "/v2/search/default"),
    ("GET", "/v2/federation"),
    ("POST", "/v2/federation"),
    ("GET", "/v2/tenant/export-policy"),
    ("PUT", "/v2/tenant/export-policy"),
    ("GET", "/v2/usage/settings"),
    ("POST", "/v2/usage/settings"),
    ("GET", "/v2/usage/events"),
    ("POST", "/v2/usage/eval"),
];

/// The unversioned probes among [`ROUTES`], served even while names are not
/// assigned (http-api.md "Health").
pub(crate) const PROBES: [&str; 2] = ["/healthz", "/readyz"];

/// The unversioned OAuth operations outside both rings, as `(METHOD, path)`
/// in docs/api/openapi.yaml's spelling, which [`ApiState::into_router`]
/// routes exactly where the deployment sets `oauth.issuer`, and not at all
/// otherwise (ADR-0031 d1, d3, d4, d5, d9; ADR-0039 d9). The served
/// contract declares these beside [`ROUTES`].
pub const OAUTH_ROUTES: &[(&str, &str)] = &[
    ("GET", "/.well-known/oauth-protected-resource/mcp"),
    ("GET", "/.well-known/oauth-authorization-server"),
    ("GET", "/oauth/authorize"),
    ("POST", "/oauth/authorize"),
    ("POST", "/oauth/register"),
    ("POST", "/oauth/token"),
];

const PAGE_LIMIT_MAX: usize = 200; // api.page_limit_max shipped default
const PAGE_LIMIT_DEFAULT: usize = 50;
const MAX_BODY_BYTES: usize = 1_048_576; // submission.max_body_size shipped default
const SERVE_TTL_SECS: u64 = 900;

/// A `/readyz` database probe the composition supplies (the transport knows
/// no sqlx — ADR-0019: adapters stay behind the ports).
pub type PingFuture = Pin<Box<dyn Future<Output = bool> + Send>>;
pub type DbPing = Arc<dyn Fn() -> PingFuture + Send + Sync>;

/// The build `/readyz` names (http-api.md "Health"). The composition supplies
/// it; the transport knows no build system. A field nothing supplied is
/// `unknown`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BuildInfo {
    pub version: String,
    pub commit: String,
    pub commit_time: String,
    pub build_time: String,
    pub rustc: String,
    pub target: String,
    pub profile: String,
}

impl BuildInfo {
    /// What a composition that supplies no build reports.
    #[must_use]
    pub fn unknown() -> Self {
        let unknown = || "unknown".to_owned();
        Self {
            version: unknown(),
            commit: unknown(),
            commit_time: unknown(),
            build_time: unknown(),
            rustc: unknown(),
            target: unknown(),
            profile: unknown(),
        }
    }

    fn to_json(&self) -> Value {
        json!({
            "version": self.version,
            "commit": self.commit,
            "commit_time": self.commit_time,
            "build_time": self.build_time,
            "rustc": self.rustc,
            "target": self.target,
            "profile": self.profile,
        })
    }
}

/// Everything the handlers share. `store` is a second handle on the journal
/// port for the reads the use-case surface does not front (the events-tail
/// `head_seq`); every invariant-bearing verb still goes through [`App`].
pub struct ApiState<J, S, C, I, Sc> {
    app: Arc<App<J, S, C, I, Sc>>,
    store: J,
    db_ping: DbPing,
    fork_check_ok: Arc<oml_app::app::WritesGate>,
    names_assigned: bool,
    /// Why the startup former-names check failed, or `None` (ADR-0091 d4).
    former_names: Option<Arc<String>>,
    /// Why the start journalled no key rotation on a chain whose head the
    /// lead's key did not sign, or `None` (ADR-0002, the amendment of
    /// 2026-12-03, d7d).
    journal_key: Option<&'static str>,
    enrollment: Arc<Mutex<Option<String>>>,
    build: Arc<BuildInfo>,
    /// The authorization request's sealer: one key per process, held in
    /// memory only (ADR-0031 d9 step 1).
    sealer: Arc<dyn HandleSealer>,
    /// The authorize page's client document fetcher (ADR-0031 d5).
    documents: oauth::Documents,
    /// The traffic layer's configuration (ADR-0042).
    traffic: traffic::Traffic,
    /// The web pages, where the composition set providers (ADR-0045 d17).
    web: Option<Arc<web::WebPages>>,
    /// The identity `oml-web` proves to present a capacity credential
    /// (ADR-0070 d2).
    web_client: session::WebClient,
    /// The operator tokens this start wrote, one per tenant (ADR-0097
    /// d19; answer 13); none, and the operator route refuses every call.
    operator: Arc<operator::OperatorTokens>,
    /// The mail relay, where the composition configured one (d20; answer
    /// 14), and what it did since the start.
    mailer: Option<Arc<dyn oml_app::ports::Mailer>>,
    mail_health: Arc<operator::MailHealth>,
    /// The deployment token this start wrote (the note of 2026-12-06 on
    /// ADR-0097 answer 13); none, and the journal-key routes refuse every
    /// call.
    deployment: Arc<journal_key::DeploymentToken>,
    /// The journal-key pre-flight's runs and its verifier (ADR-0002 d7i).
    journal_runs: Arc<journal_key::JournalKeyRuns>,
}

impl<J: Clone, S, C, I, Sc> Clone for ApiState<J, S, C, I, Sc> {
    fn clone(&self) -> Self {
        Self {
            app: Arc::clone(&self.app),
            store: self.store.clone(),
            db_ping: Arc::clone(&self.db_ping),
            fork_check_ok: Arc::clone(&self.fork_check_ok),
            names_assigned: self.names_assigned,
            former_names: self.former_names.clone(),
            journal_key: self.journal_key,
            enrollment: Arc::clone(&self.enrollment),
            build: Arc::clone(&self.build),
            sealer: Arc::clone(&self.sealer),
            documents: self.documents.clone(),
            traffic: self.traffic.clone(),
            web: self.web.clone(),
            web_client: self.web_client.clone(),
            operator: Arc::clone(&self.operator),
            mailer: self.mailer.clone(),
            mail_health: Arc::clone(&self.mail_health),
            deployment: Arc::clone(&self.deployment),
            journal_runs: Arc::clone(&self.journal_runs),
        }
    }
}

/// `OML-Writes-Closed: <cause>[; detail=<detail>]` on every answer while the
/// lead's writes are closed, authenticated or not; the state is public on
/// `/readyz` already, and the console reads it off the reads it makes
/// (ADR-0002 d7k).
async fn writes_closed_header(
    State(gate): State<Arc<oml_app::app::WritesGate>>,
    request: axum::extract::Request,
    next: axum::middleware::Next,
) -> Response {
    let mut response = next.run(request).await;
    if let Some(closed) = gate.closed() {
        let value = oml_page::writes_closed::header_value(closed.cause.as_str(), closed.detail);
        if let Ok(value) = HeaderValue::from_str(&value) {
            response
                .headers_mut()
                .insert(HeaderName::from_static(WRITES_CLOSED_HEADER), value);
        }
    }
    response
}

/// [`oml_page::writes_closed::HEADER`] as the `http` crate spells a name.
const WRITES_CLOSED_HEADER: &str = "oml-writes-closed";

/// The router needs the connection store as well, for the OAuth routes; a
/// composition's store is both ports.
impl<J, S, C, I, Sc> ApiState<J, S, C, I, Sc>
where
    J: JournalStore + ConnectionStore + WebStore + Clone + 'static,
    S: Signer + 'static,
    C: Clock + 'static,
    I: IdGen + 'static,
    Sc: Scanner + 'static,
{
    /// The two rings plus the unversioned probes, as one axum router, built
    /// from [`ROUTES`] so that it routes exactly what that table names, and
    /// `/mcp` beside them; where `oauth.issuer` is set, the [`OAUTH_ROUTES`]
    /// outside both rings ([`oauth`]); only the probes while names are not
    /// assigned.
    pub fn into_router(self) -> Router {
        let traffic = self.traffic.clone();
        let gate = Arc::clone(&self.fork_check_ok);
        let mut probes = Router::new();
        let mut rings = Router::new();
        for &(method, path) in ROUTES {
            let handler = Self::handler(method, path);
            if PROBES.contains(&path) {
                probes = probes.route(path, handler);
            } else {
                rings = rings.route(path, handler);
            }
        }
        let router = if self.names_assigned {
            let router = probes
                .merge(rings)
                .route("/mcp", post(Self::mcp).get(mcp::mcp_get));
            let router = self.with_oauth_routes(router);
            // A capacity credential is resolved, or refused, before any
            // handler reads `Authorization` (ADR-0070 d2).
            self.with_web_routes(router)
                .layer(axum::middleware::from_fn_with_state(
                    self.clone(),
                    Self::session_gate,
                ))
                .with_state(self)
        } else {
            probes.fallback(names_unassigned).with_state(self)
        };
        // Outside every route, the fallback and axum's own 404 and 405
        // included (ADR-0042 d1, d4); the panic guard just inside it, so a
        // handler's panic is a named 500, never a dropped connection.
        // Outermost, every answer names closed writes (ADR-0002 d7k).
        traffic::guard(router, traffic).layer(axum::middleware::from_fn_with_state(
            gate,
            writes_closed_header,
        ))
    }

    /// The handler of one [`ROUTES`] entry. A table entry with no handler
    /// here panics when the router is built, which every router test does.
    fn handler(method: &str, path: &str) -> MethodRouter<Self> {
        match (method, path) {
            ("GET", "/healthz") => get(healthz),
            ("GET", "/readyz") => get(Self::readyz),
            ("POST", "/v1/memories") => post(Self::submit),
            ("GET", "/v1/memories") => get(Self::list_memories),
            ("POST", "/v1/memories/recall") => post(Self::recall),
            ("POST", "/v1/memories/preview") => post(Self::preview),
            ("GET", "/v1/memories/{artifact_id}") => get(Self::get_memory),
            ("POST", "/v1/memories/{artifact_id}/supersede") => post(Self::supersede),
            ("POST", "/v1/memories/{artifact_id}/source-check") => post(Self::source_check),
            ("POST", "/v1/memories/{artifact_id}/withdraw") => post(Self::withdraw),
            ("GET", "/v1/guardrails") => get(Self::guardrails),
            ("GET", "/v1/skills") => get(Self::skills),
            ("POST", "/v2/review/next") => post(Self::review_next),
            ("POST", "/v2/review/verdicts") => post(Self::review_verdicts),
            ("GET", "/v2/review/held") => get(Self::review_held),
            ("POST", "/v2/review/verdicts/bulk") => post(Self::review_bulk),
            ("GET", "/v2/review/queue") => get(Self::review_queue),
            ("GET", "/v2/todo/counts") => get(Self::todo_counts),
            ("GET", "/v2/review/briefs") => get(Self::brief_proposals),
            ("GET", "/v2/admin/todo/counts") => get(Self::admin_todo_counts),
            ("GET", "/v2/keys") => get(Self::list_keys),
            ("POST", "/v2/keys") => post(Self::issue_key),
            ("GET", "/v2/keys/{key}") => get(Self::get_key),
            ("POST", "/v2/keys/{key}/denials") => post(Self::deny_key),
            ("POST", "/v2/keys/{key}/limits") => post(Self::set_key_limits),
            ("POST", "/v2/keys/{key}/binding") => post(Self::set_key_binding),
            ("POST", "/v2/keys/{key}/rotate") => post(Self::rotate_key),
            ("POST", "/v2/keys/{key}/revoke") => post(Self::revoke_key_route),
            ("POST", "/v2/keys/self/link") => post(Self::link_self_route),
            ("POST", "/v2/keys/self/convert") => post(Self::convert_self_route),
            ("POST", "/v2/keys/{key}/link") => post(Self::link_key),
            ("POST", "/v2/keys/{key}/unlink") => post(Self::unlink_key),
            ("POST", "/v2/keys/{key}/accept_link") => post(Self::accept_key_link),
            ("POST", "/v2/keys/{key}/connect-codes") => post(Self::mint_connect_code),
            ("POST", "/v2/keys/{key}/connections/{connection_id}/revoke") => {
                post(Self::revoke_connection)
            }
            ("GET", "/v2/whoami") => get(Self::whoami),
            ("POST", "/v2/crews") => post(Self::create_crew),
            ("GET", "/v2/crews") => get(Self::list_crews),
            ("GET", "/v2/crews/{crew}") => get(Self::get_crew),
            ("POST", "/v2/crews/{crew}/update") => post(Self::update_crew),
            ("POST", "/v2/workspaces") => post(Self::create_workspace),
            ("GET", "/v2/workspaces/{workspace}") => get(Self::get_workspace),
            ("GET", "/v2/workspaces/{workspace}/tree") => get(Self::workspace_tree),
            ("GET", "/v2/workspaces/{workspace}/offers") => get(Self::workspace_offers),
            ("POST", "/v2/workspaces/{workspace}/crew") => post(Self::set_workspace_crew),
            ("POST", "/v2/workspaces/{workspace}/mode") => post(Self::set_workspace_mode),
            ("POST", "/v2/workspaces/{workspace}/federation") => {
                post(Self::set_workspace_federation)
            }
            ("POST", "/v2/workspaces/{workspace}/public") => post(Self::set_workspace_public),
            ("POST", "/v2/workspaces/{workspace}/exports") => post(Self::export_workspace_route),
            ("POST", "/v2/workspaces/{workspace}/export-allowance") => {
                post(Self::set_export_allowance_route)
            }
            ("POST", "/v2/workspaces/{workspace}/releases") => post(Self::propose_release_route),
            ("GET", "/v2/workspaces/{workspace}/releases") => get(Self::list_releases_route),
            ("GET", "/v2/workspaces/{workspace}/releases/{release}") => {
                get(Self::get_release_route)
            }
            ("POST", "/v2/workspaces/{workspace}/releases/{release}/ratify") => {
                post(Self::ratify_release_route)
            }
            ("POST", "/v2/workspaces/{workspace}/releases/{release}/withdraw") => {
                post(Self::withdraw_release_route)
            }
            ("POST", "/v2/workspaces/{workspace}/releases/{release}/acknowledge") => {
                post(Self::acknowledge_release_route)
            }
            ("POST", "/v2/workspaces/{workspace}/releases/{release}/gates/{gate}/override") => {
                post(Self::override_gate_route)
            }
            ("GET", "/v2/workspaces/{workspace}/consumers") => get(Self::consumers_route),
            ("POST", "/v2/workspaces/{workspace}/restore") => post(Self::restore_release_route),
            ("POST", "/v2/workspaces/{workspace}/test-runs") => post(Self::run_tests_route),
            ("GET", "/v2/workspaces/{workspace}/test-runs/{run}") => get(Self::get_test_run_route),
            ("GET", "/v2/workspaces/{workspace}/impact") => get(Self::impact_route),
            ("GET", "/v2/workspaces/{workspace}/gates") => get(Self::gate_list_route),
            ("POST", "/v2/workspaces/{workspace}/gates") => post(Self::propose_gates_route),
            ("POST", "/v2/workspaces/{workspace}/gates/{proposal}/ratify") => {
                post(Self::ratify_gates_route)
            }
            ("POST", "/v2/workspaces/{workspace}/gates/{proposal}/withdraw") => {
                post(Self::withdraw_gates_route)
            }
            ("POST", "/v2/workspaces/{workspace}/gates/{proposal}/reject") => {
                post(Self::reject_gates_route)
            }
            ("GET", "/v2/review/gates") => get(Self::review_gates_route),
            ("POST", "/v2/workspaces/{workspace}/transitions") => post(Self::propose_transition),
            ("POST", "/v2/workspaces/{workspace}/transitions/{transition_id}/ratify") => {
                post(Self::ratify_transition)
            }
            ("POST", "/v2/workspaces/{workspace}/transitions/{transition_id}/withdraw") => {
                post(Self::withdraw_transition)
            }
            ("POST", "/v2/workspaces/{workspace}/transitions/{transition_id}/reject") => {
                post(Self::reject_transition)
            }
            ("GET", "/v2/edges") => get(Self::list_edges),
            ("POST", "/v2/edges") => post(Self::propose_edge),
            ("POST", "/v2/edges/{edge_id}/ratify") => post(Self::ratify_edge),
            ("GET", "/v2/events") => get(Self::events_tail),
            ("POST", "/v2/bootstrap/claim") => post(Self::bootstrap_claim),
            ("GET", "/v2/web/emails") => get(Self::list_web_emails),
            ("GET", "/v2/web/users") => get(Self::list_web_users),
            ("POST", "/v2/web/emails") => post(Self::allow_web_email),
            ("POST", "/v2/web/emails/remove") => post(Self::remove_web_email),
            ("POST", "/v2/web/emails/accept") => post(Self::accept_web_email),
            ("POST", "/v2/web/emails/decline") => post(Self::decline_web_email),
            ("POST", "/v2/web/users/{user}/capacities") => post(Self::grant_capacities),
            ("POST", "/v2/web/users/{user}/quota") => post(Self::set_quota),
            ("POST", "/v2/web/users/{user}/disable") => post(Self::disable_user),
            ("POST", "/v2/web/users/{user}/deletion/close") => post(Self::close_deletion),
            ("POST", "/v2/web/users/{user}/relink-keys") => post(Self::relink_keys),
            ("POST", "/v2/web/users/{user}/enable") => post(Self::enable_user),
            ("POST", "/v2/web/session/end") => post(Self::end_session),
            ("GET", "/v2/web/export") => get(Self::export_web_person),
            ("GET", "/v2/web/admin-reads") => get(Self::own_admin_reads_route),
            ("GET", "/v2/web/notices") => get(Self::notices_route),
            ("POST", "/v2/web/notices/{notice}/dismiss") => post(Self::notice_dismiss_route),
            ("POST", "/v2/web/notices/{notice}/keys/{key}/keep") => {
                post(Self::notice_keep_key_route)
            }
            ("POST", "/v2/web/notices/{notice}/keep") => post(Self::notice_keep_route),
            ("POST", "/v2/web/deletion-requests") => post(Self::request_deletion),
            ("POST", "/v2/admin/memories/search") => post(Self::admin_search_route),
            ("GET", "/v2/admin/memories/{artifact_id}") => get(Self::admin_read_route),
            ("POST", "/v2/admin/investigations") => post(Self::investigation_open_route),
            ("GET", "/v2/admin/investigations") => get(Self::investigations_route),
            ("POST", "/v2/admin/investigations/{investigation_id}/close") => {
                post(Self::investigation_close_route)
            }
            ("POST", "/v2/admin/fixes") => post(Self::fix_route),
            ("GET", "/v2/admin/fixes") => get(Self::admin_fixes_route),
            ("GET", "/v2/admin/releases") => get(Self::admin_releases_route),
            ("GET", "/v2/admin/imports") => get(Self::admin_imports_route),
            ("GET", "/v2/admin/releases/{release}") => get(Self::admin_release_route),
            ("GET", "/v2/admin/acts") => get(Self::admin_acts_route),
            ("POST", "/v2/admin/acts/{act}/confirm") => post(Self::admin_act_confirm_route),
            ("POST", "/v2/admin/acts/{act}/decline") => post(Self::admin_act_decline_route),
            ("POST", "/v2/admin/acts/{act}/accept") => post(Self::admin_act_accept_route),
            ("POST", "/v2/admin/acts/{act}/contest") => post(Self::admin_act_contest_route),
            ("POST", "/v2/admin/acts/{act}/settle") => post(Self::admin_act_settle_route),
            ("POST", "/v2/operator/tenants/{tenant}/acts/{act}/settle") => {
                post(Self::operator_settle_route)
            }
            ("POST", "/v2/operator/tenants/{tenant}/recover") => post(Self::operator_recover_route),
            ("POST", "/v2/operator/journal-key/verify") => post(Self::journal_key_verify_route),
            ("GET", "/v2/operator/journal-key/verify/{run_id}") => get(Self::journal_key_run_route),
            ("GET", "/v2/operator/journal-key") => get(Self::journal_key_status_route),
            ("GET", "/v2/review/fixes") => get(Self::review_fixes_route),
            ("GET", "/v2/review/releases") => get(Self::review_releases_route),
            ("GET", "/v2/review/withdrawals") => get(Self::review_withdrawals_route),
            ("POST", "/v2/review/fixes/{fix_id}/confirm") => post(Self::fix_confirm_route),
            ("POST", "/v2/review/fixes/{fix_id}/revert") => post(Self::fix_revert_route),
            ("GET", "/v2/admin/rescan") => get(Self::rescan_route),
            ("POST", "/v2/admin/rescan") => post(Self::rescan_record_route),
            ("GET", "/v1/account/usage") => get(Self::account_usage_route),
            ("GET", "/v2/admin/accounts/{account}/usage") => get(Self::admin_account_usage_route),
            ("PUT", "/v2/admin/accounts/{account}/profile") => put(Self::set_account_profile_route),
            ("DELETE", "/v2/admin/accounts/{account}/profile") => {
                delete(Self::clear_account_profile_route)
            }
            ("POST", "/v2/uploads") => post(Self::open_upload_route),
            // One part and a little over: the default body limit is 2 MB
            // (ADR-0004 d3, as amended 2026-11-17).
            ("PUT", "/v2/uploads/{upload_id}/parts/{part}") => put(Self::put_upload_part_route)
                .layer(axum::extract::DefaultBodyLimit::max(
                    uploads::PART_BODY_LIMIT,
                )),
            ("GET", "/v2/uploads/{upload_id}") => get(Self::upload_status_route),
            ("POST", "/v2/uploads/{upload_id}/complete") => post(Self::complete_upload_route),
            ("DELETE", "/v2/uploads/{upload_id}") => delete(Self::abandon_upload_route),
            ("POST", "/v2/imports") => post(Self::import_route),
            ("GET", "/v2/imports") => get(Self::list_imports_route),
            ("GET", "/v2/imports/{import_id}") => get(Self::import_status_route),
            ("GET", "/v2/admin/usage") => get(Self::admin_usage_route),
            ("GET", "/v2/admin/usage/drift") => get(Self::admin_usage_drift_route),
            ("GET", "/v2/search") => get(Self::search_settings),
            ("POST", "/v2/search/default") => post(Self::set_search_default),
            ("GET", "/v2/federation") => get(Self::federation_settings),
            ("POST", "/v2/federation") => post(Self::set_federation_policy),
            ("GET", "/v2/tenant/export-policy") => get(Self::export_settings_route),
            ("PUT", "/v2/tenant/export-policy") => put(Self::set_export_policy_route),
            ("GET", "/v2/usage/settings") => get(Self::usage_settings),
            ("POST", "/v2/usage/settings") => post(Self::set_usage_settings),
            ("GET", "/v2/usage/events") => get(Self::usage_events),
            ("POST", "/v2/usage/eval") => post(Self::usage_eval),
            _ => panic!("{method} {path} is in ROUTES with no handler"),
        }
    }
}

impl<J, S, C, I, Sc> ApiState<J, S, C, I, Sc>
where
    J: JournalStore + ConnectionStore + WebStore + Clone + 'static,
    S: Signer + 'static,
    C: Clock + 'static,
    I: IdGen + 'static,
    Sc: Scanner + 'static,
{
    /// `fork_check_ok: false` means the startup fork check (ADR-0002 d7) did
    /// not verify: `/readyz` answers 503 and every write answers
    /// `system.unavailable` (http-api.md "Health").
    pub fn new(
        app: Arc<App<J, S, C, I, Sc>>,
        store: J,
        db_ping: DbPing,
        fork_check_ok: bool,
        enrollment_token: Option<String>,
    ) -> Self {
        // One writes-open state: the app's, which every seal reads, so a
        // route or task that forgets `require_writes_open` still signs
        // nothing (ADR-0002 d7f).
        app.set_writes_open(fork_check_ok);
        let fork_check_ok = app.writes_gate();
        Self {
            app,
            store,
            db_ping,
            fork_check_ok,
            names_assigned: true,
            former_names: None,
            journal_key: None,
            enrollment: Arc::new(Mutex::new(enrollment_token)),
            build: Arc::new(BuildInfo::unknown()),
            sealer: Arc::new(oauth::seal::AeadSealer::generate()),
            documents: oauth::Documents::default(),
            traffic: traffic::Traffic::default(),
            web: None,
            web_client: session::WebClient::default(),
            operator: Arc::default(),
            mailer: None,
            mail_health: Arc::default(),
            deployment: Arc::default(),
            journal_runs: Arc::default(),
        }
    }

    /// The fetcher of client ID metadata documents the authorize page
    /// reads through (ADR-0031 d5); without one every document fetch
    /// fails, so a document client is `oauth.client_invalid` and the page
    /// makes no outbound call.
    #[must_use]
    pub fn with_document_fetcher<F: ClientDocumentFetcher + 'static>(mut self, fetcher: F) -> Self {
        self.documents = oauth::Documents::new(fetcher);
        self
    }

    /// The traffic layer's configuration: the trusted proxies the request
    /// line reads the client address through (ADR-0042 d7). Without it no
    /// proxy is trusted.
    #[must_use]
    pub fn with_traffic(mut self, traffic: traffic::Traffic) -> Self {
        self.traffic = traffic;
        self
    }

    /// The web pages over their providers (ADR-0045 d1, d17): routed where
    /// `oauth.issuer` is also set. Without it no web route exists.
    #[must_use]
    pub fn with_web(mut self, pages: web::WebPages) -> Self {
        self.web = Some(Arc::new(pages));
        self
    }

    /// The identity `oml-web` proves when it presents a capacity
    /// credential: `web.client_secret`, `web.client_subject`, or both
    /// (ADR-0070 d2). Without it every capacity credential is refused.
    #[must_use]
    pub fn with_web_client(mut self, web_client: session::WebClient) -> Self {
        self.web_client = web_client;
        self
    }

    /// The operator tokens the start wrote (ADR-0097 d19; answer 13).
    #[must_use]
    pub fn with_operator_tokens(mut self, tokens: operator::OperatorTokens) -> Self {
        self.operator = Arc::new(tokens);
        self
    }

    /// The deployment token the start wrote (the note of 2026-12-06 on
    /// ADR-0097 answer 13): the journal-key routes admit it alone.
    #[must_use]
    pub fn with_deployment_token(mut self, token: journal_key::DeploymentToken) -> Self {
        self.deployment = Arc::new(token);
        self
    }

    /// The journal verifier the pre-flight and status routes run (ADR-0002
    /// d7i); without it they answer `system.unavailable`.
    #[must_use]
    pub fn with_journal_verifier(
        mut self,
        verifier: Arc<dyn journal_key::JournalVerifier>,
    ) -> Self {
        self.journal_runs = Arc::new(journal_key::JournalKeyRuns::new(verifier));
        self
    }

    /// The mail relay the recovery and settlement emails go to (ADR-0097
    /// d20; answer 14).
    #[must_use]
    pub fn with_mailer(mut self, mailer: Arc<dyn oml_app::ports::Mailer>) -> Self {
        self.mailer = Some(mailer);
        self
    }

    /// The build `/readyz` reports; without it every build field is `unknown`.
    #[must_use]
    pub fn with_build(mut self, build: BuildInfo) -> Self {
        self.build = Arc::new(build);
        self
    }

    /// The startup former-names check's failure, `None` when every stored
    /// event reads in the current names: `/readyz` then reports
    /// `former_names` not ready and names `journal_unmapped_former_name`
    /// (ADR-0091 d4).
    #[must_use]
    pub fn with_former_names(mut self, failure: Option<String>) -> Self {
        self.former_names = failure.map(Arc::new);
        self
    }

    /// Why the start refused a changed journal key, `None` when every
    /// chain's head is the lead's key's or its rotation is journalled:
    /// `/readyz` then reports `journal_key` not ready with that detail,
    /// `no_previous_key`, `previous_key_mismatch`, `cross_sig_invalid` or
    /// `previous_chain_unverified` (ADR-0002, the amendment of 2026-12-03,
    /// d7d; note of 2026-12-04, d7g).
    #[must_use]
    pub fn with_journal_key(mut self, refusal: Option<&'static str>) -> Self {
        self.journal_key = refusal;
        self
    }

    /// The composition's startup names check. `false` means the lead's
    /// start, which names every row that predates names before it serves
    /// (ADR-0026 d11; http-api.md "Rows created before names"), left a row
    /// with no name: `/readyz` reports `names_assigned` not ready and every
    /// route but the two probes answers `system.unavailable` with that
    /// reason, so no request reaches a row with no name. Without the call
    /// every row is taken as named.
    #[must_use]
    pub fn with_names_assigned(mut self, names_assigned: bool) -> Self {
        self.names_assigned = names_assigned;
        self
    }

    /// Writes are refused while the one writes-open state is closed, naming
    /// its cause, detail and remedy (errors.md `system.unavailable`;
    /// ADR-0002 d7f, d7k).
    fn require_writes_open(&self) -> Result<(), ApiError> {
        match self.fork_check_ok.closed() {
            None => Ok(()),
            Some(closed) => Err(ApiError::writes_closed(closed)),
        }
    }

    // -- handlers -------------------------------------------------------------

    async fn readyz(State(st): State<Self>, rid: Rid) -> Response {
        let postgres_ok = (st.db_ping)().await;
        let fork_ok = st.fork_check_ok.is_open();
        let ready = postgres_ok
            && fork_ok
            && st.names_assigned
            && st.former_names.is_none()
            && st.journal_key.is_none();
        let body = json!({
            "status": if ready { "ok" } else { "unavailable" },
            "checks": {
                "postgres": if postgres_ok { "ok" } else { "unreachable" },
                "fork_check": if fork_ok { "ok" } else { "failed" },
                "names_assigned": if st.names_assigned { "ok" } else { "unassigned" },
                // Doctor's journal_unmapped_former_name line reads it; what
                // the check found is the lead's start log's, never this
                // answer's, which answers anyone (ADR-0091 d4).
                "former_names": if st.former_names.is_none() { "ok" } else { "unmapped" },
                // Doctor's journal.key_changed line reads it: a changed
                // journal key the start journalled no rotation for
                // (ADR-0002, the amendment of 2026-12-03, d7d).
                "journal_key": st.journal_key.unwrap_or("ok"),
                // Doctor's fork_check line reads it: a journal check on the
                // running server found an event that does not verify and
                // closed writes (ADR-0002 d7j).
                "journal_chain": match st.fork_check_ok.closed() {
                    Some(closed) if closed.detail == Some(journal_key::CHAIN_UNVERIFIED) => {
                        journal_key::CHAIN_UNVERIFIED
                    }
                    _ => "ok",
                },
            },
            // Ready or not, the probe names the build it belongs to.
            "build": st.build.to_json(),
            // The lead's oauth.issuer, or null: doctor reads whether
            // connections are on here, off the route it checks (ADR-0031 d14).
            "oauth_issuer": st.app.oauth_issuer().map(|issuer| issuer.as_str()),
            // The web pages' providers, or null where the pages are off:
            // doctor's web line reads it (ADR-0045 d18); their failed
            // exchanges are the metrics listener's (ADR-0054 d1).
            "web": st.web.as_ref().filter(|_| st.app.oauth_issuer().is_some()).map(|w| w.readyz()),
            // Which client identity oml-web proves to present a capacity
            // credential, `none` where neither is set: doctor warns then,
            // and every capacity credential is refused (ADR-0070 d2).
            "web_client": st.web_client.identity(),
            // Whether this start wrote its operator tokens: doctor's
            // operator.token_unwritten reads it (ADR-0097 d19; answer 13).
            // No count: the probe answers anyone.
            "operator_tokens": st.operator.state(),
            // Whether this start wrote its deployment token: doctor's
            // operator.deployment_token_unwritten reads it (the note of
            // 2026-12-06 on ADR-0097 answer 13).
            "deployment_token": st.deployment.state(),
            // The claim formats this build serves and the adapters that
            // derive their search text: doctor's formats line reads them
            // (ADR-0056 d14).
            "formats": {
                "enabled": st.app.formats().allowed(),
                "adapters": st.app.formats().adapters(),
            },
            // The scanner's rule set, how many rules it loaded and whether
            // the personal-data rules are on: doctor's scan line reads them
            // (ADR-0065 d11). Its findings are the metrics listener's.
            "scan": st.app.scanner_info().map(|i| json!({
                "version": i.version,
                "rules": i.rules,
                "pii": i.pii,
            })),
            // The served search pipelines and the deployment's default:
            // doctor's search line reads them (ADR-0049 d8).
            "search": {
                "enabled": st.app.search_config().enabled().iter().map(|p| p.as_str()).collect::<Vec<_>>(),
                "default": st.app.search_config().default_pipeline().as_str(),
                // The reranker the reranking pipelines call and its policy:
                // doctor's rerank line reads them (ADR-0053 d9). The stages
                // it skipped are counted on the metrics listener,
                // oml_reranks_total, never here (ADR-0054 d1).
                "rerank": st.app.reranker_model().map(|model| {
                    let policy = st.app.search_config().rerank();
                    json!({
                        "model": model,
                        "depth": policy.depth,
                        "floor": policy.floor.map(relevance),
                    })
                }),
                // The learned sparse encoder the sparse pipelines read, or
                // null: doctor's search_sparse_model line reads it
                // (ADR-0052 d16). Its backlog is per tenant, read by an
                // admin through GET /v2/search, and summed on the metrics
                // listener, never here.
                "sparse": st.app.sparse_model().map(|model| json!({ "model": model })),
                // No count of any kind: recalls, skipped reranks and failed
                // sign-ins are every tenant's traffic, and this probe
                // answers anyone; they are the metrics listener's
                // (ADR-0042 d11; ADR-0052 d12; ADR-0054 d1).
            },
        });
        let status = if ready {
            StatusCode::OK
        } else {
            StatusCode::SERVICE_UNAVAILABLE
        };
        finish(&rid, Ok(json_response(status, &body)))
    }

    async fn submit(State(st): State<Self>, rid: Rid, headers: HeaderMap, body: Bytes) -> Response {
        finish(&rid, Self::submit_inner(&st, &headers, &body, None).await)
    }

    async fn submit_inner(
        st: &Self,
        headers: &HeaderMap,
        body: &Bytes,
        connection: Option<&Caller>,
    ) -> Result<Response, ApiError> {
        st.require_writes_open()?;
        let acting = acting(headers, connection)?;
        refuse_workarea_header(headers, "/workspace")?;
        let idem_key = idempotency_key(headers)?;
        let app_req = submit_request(headers, body, idem_key)?;
        let outcome = retry_chain(|| st.app.submit_memory(acting.bearer(), &app_req))
            .await
            .map_err(|e| map_app_error(e, ErrorContext::Write))?;
        let r = &outcome.receipt;
        let mut response = json_response(
            StatusCode::ACCEPTED,
            // SubmitAccepted: a submit captures a new claim, never a
            // supersession, so it replaces nothing and retires nothing.
            &json!({
                "artifact_id": r.memory_id,
                "claim_key": r.claim_key,
                "version": r.version,
                "state": r.state,
                "plaintext_digest": r.body_digest,
                "journal_seq": r.journal_seq,
                "workspace_id": r.workspace_id,
                "retirement": false,
                "replaces": Value::Null,
                "similar": similar_json(&r.similar),
            }),
        );
        if outcome.replayed {
            // The stored response, flagged (http-api.md idempotency table).
            response
                .headers_mut()
                .insert("idempotency-replay", HeaderValue::from_static("true"));
        }
        Ok(response)
    }

    async fn list_memories(
        State(st): State<Self>,
        rid: Rid,
        query: Result<Query<Vec<(String, String)>>, QueryRejection>,
        headers: HeaderMap,
    ) -> Response {
        let result = match query {
            Ok(Query(params)) => {
                Self::list_memories_inner(&st, &params, &headers, false, None).await
            }
            Err(e) => Err(ApiError::validation(format!(
                "the query string is not this operation's shape: {e}"
            ))),
        };
        finish(&rid, result)
    }

    /// The scoped listing of kind `document` behind MCP's `resources/list`
    /// and `resources/read` (ADR-0081 d6): `params` as `GET /v1/memories`
    /// takes them, `kind` set here, the rows as the app serves them, so a
    /// resource's size is its body's bytes and no text crosses the ring
    /// as JSON. `bodies` false reads no body, for `resources/list` (#486).
    pub(crate) async fn documents_inner(
        st: &Self,
        params: &[(String, String)],
        headers: &HeaderMap,
        connection: Option<&Caller>,
        bodies: bool,
    ) -> Result<oml_app::types::MemoryPage, ApiError> {
        let acting = acting(headers, connection)?;
        let mut params = params.to_vec();
        params.push(("kinds".to_owned(), "document".to_owned()));
        let mut req = list_request(&params)?;
        req.bodies = bodies;
        st.app
            .list_memories(acting.bearer(), &req)
            .await
            .map_err(|e| map_app_error(e, ErrorContext::Write))
    }

    /// `GET /v1/memories`: the own-work listing with `own=true`, else the
    /// catalog, the scoped listing with its counts on the first page, each
    /// item a catalog entry without text, newest first (http-api.md search;
    /// ADR-0025 d13; ADR-0092 d6). The query's `workspace` is the subtree
    /// either reads (ADR-0039 d4, d7). The `include_text` argument is the
    /// caller's default, `oml_read`'s own-work mode passing true (ADR-0092
    /// d12 reading 3); the query's `include_text`, when sent, wins over it
    /// on every listing. `with_own` or `author` read the web console's
    /// merged list instead (ADR-0070 d5).
    async fn list_memories_inner(
        st: &Self,
        params: &[(String, String)],
        headers: &HeaderMap,
        include_text: bool,
        connection: Option<&Caller>,
    ) -> Result<Response, ApiError> {
        let acting = acting(headers, connection)?;
        refuse_workarea_header(headers, "workspace")?;
        if params.iter().any(|(n, v)| {
            (n == "with_own" && v == "true") || (n == "mine" && v != "false") || n == "author"
        }) {
            // as_of reads the scoped listing alone (ADR-0059 d19).
            if params.iter().any(|(n, _)| n == "as_of") {
                return Err(ApiError::validation(
                    "as_of reads the scoped listing: it does not combine with own, with_own, author or tip",
                )
                .with_details(json!({ "field": "as_of" })));
            }
            return Self::list_with_own_inner(st, params, &acting, include_text).await;
        }
        let mut req = list_request(params)?;
        // The scoped read is the catalog: counts on its first page (ADR-0092
        // d6). `include_text` sent wins over the caller's default.
        req.counts = !req.own;
        let include_text = params
            .iter()
            .find(|(n, _)| n == "include_text")
            .map_or(include_text, |(_, v)| v == "true");
        let page = st
            .app
            .list_memories(acting.bearer(), &req)
            .await
            .map_err(|e| map_app_error(e, ErrorContext::Write))?;
        let mut body = json!({
            "items": page
                .items
                .iter()
                .map(|m| catalog_item_json(m, include_text, page.marks.get(&m.memory.memory_id)))
                .collect::<Vec<_>>(),
            "next_cursor": page.next_cursor,
        });
        if let (Some(counts), Some(obj)) = (&page.counts, body.as_object_mut()) {
            obj.insert("counts".to_owned(), counts_json(counts));
        }
        Ok(json_response(StatusCode::OK, &body))
    }

    /// `GET /v1/memories` with `with_own=true` or `author`: the scoped
    /// listing at `universe` (or at `workspace`) and the caller's own rows,
    /// every key naming its user's for a person's web session key, merged
    /// newest first under one cursor, a row in both once; `author`, one of
    /// those keys by name, drops the scoped part, and a key that is not the
    /// caller's is `access.not_found` (ADR-0045 d22, d23; ADR-0070 d5).
    async fn list_with_own_inner(
        st: &Self,
        params: &[(String, String)],
        acting: &Acting<'_>,
        mut include_text: bool,
    ) -> Result<Response, ApiError> {
        let mut req = oml_app::app::WebListRequest {
            limit: PAGE_LIMIT_DEFAULT,
            ..oml_app::app::WebListRequest::default()
        };
        let mut seen = HashSet::new();
        for (name, value) in params {
            // A comma list of kinds (ADR-0082 d8 item 3), named `kinds` and
            // sent comma-separated or repeated, every kind named once in the
            // filter, as the catalog's is (ADR-0092 d6).
            if name == "kinds" {
                for kind in value.split(',') {
                    let kind = parse_kind(kind)
                        .map_err(|e| e.with_details(json!({ "field": "kinds" })))?;
                    if !req.kinds.contains(&kind) {
                        req.kinds.push(kind);
                    }
                }
                continue;
            }
            if !seen.insert(name.as_str()) {
                return Err(ApiError::validation(format!(
                    "the query parameter {name} is given more than once"
                )));
            }
            match name.as_str() {
                "with_own" if value == "true" || value == "false" => {}
                "with_own" => return Err(ApiError::validation("with_own must be true or false")),
                // own's default, which a generated client sends, reads as
                // absent; own=true stays its own listing.
                "own" if value == "false" => {}
                // Each item with its text, as the console's list shows it
                // (ADR-0070 d5).
                "include_text" if value == "true" => include_text = true,
                "include_text" if value == "false" => {}
                "include_text" => {
                    return Err(ApiError::validation("include_text must be true or false")
                        .with_details(json!({ "field": "include_text" })));
                }
                "author" => {
                    req.author = Some(Name::parse(value).map_err(|e| {
                        ApiError::validation(format!("author {value:?} is not a key's name: {e}"))
                            .with_details(json!({ "field": "author" }))
                    })?);
                }
                "workspace" => req.workspace = Some(reference("workspace", value)?),
                "mine" if value == "true" => req.mine = true,
                "mine" if value == "false" => {}
                "mine" => {
                    return Err(ApiError::validation("mine must be true or false")
                        .with_details(json!({ "field": "mine" })));
                }
                // A comma list of the admin read's states (ADR-0083 d3).
                "state" => {
                    req.states = value
                        .split(',')
                        .map(|v| {
                            oml_app::types::AdminState::parse(v).ok_or_else(|| {
                                ApiError::validation(
                                    "state is a comma list of held, promoted, superseded, rejected, demoted and withdrawn",
                                )
                                .with_details(json!({ "field": "state" }))
                            })
                        })
                        .collect::<Result<_, _>>()?;
                }
                "kind" => return Err(ApiError::renamed("kind", "kinds")),
                "promoted_since" => {
                    req.promoted_since = Some(parse_date_time(value).ok_or_else(|| {
                        ApiError::validation(
                            "promoted_since must be an RFC 3339 date-time with an offset and at most microsecond precision",
                        )
                        .with_details(json!({ "field": "promoted_since" }))
                    })?);
                }
                "origin_kinds" => {
                    let kinds = origin_grammar::parse_kinds(value.split(',')).map_err(|why| {
                        ApiError::validation(format!("origin_kinds: {why}"))
                            .with_details(json!({ "field": "origin_kinds" }))
                    })?;
                    if kinds.len() != 1 {
                        return Err(ApiError::validation(
                            "origin_kinds names one kind with with_own or author",
                        )
                        .with_details(json!({ "field": "origin_kinds" })));
                    }
                    req.origin = kinds.first().copied();
                }
                "limit" => req.limit = page_limit(value)?,
                "cursor" => req.cursor = Some(value.clone()),
                other => {
                    return Err(ApiError::validation(format!(
                        "the query parameter {other:?} does not combine with with_own, mine or author"
                    )));
                }
            }
        }
        let caller = st
            .app
            .caller(acting.bearer())
            .await
            .map_err(|e| map_app_error(e, ErrorContext::Write))?;
        let page = st
            .app
            .list_memories_with_own(&caller, &req)
            .await
            .map_err(|e| map_app_error(e, ErrorContext::Write))?;
        Ok(json_response(
            StatusCode::OK,
            &json!({
                "items": page.items.iter().map(|m| memory_json(m, include_text)).collect::<Vec<_>>(),
                "next_cursor": page.next_cursor,
            }),
        ))
    }

    async fn get_memory(
        State(st): State<Self>,
        rid: Rid,
        Path(artifact_id): Path<String>,
        query: Result<Query<Vec<(String, String)>>, QueryRejection>,
        headers: HeaderMap,
    ) -> Response {
        let result = match query {
            Ok(Query(params)) => match get_as_of(&params) {
                Ok(as_of) => {
                    Self::get_memory_inner(&st, &artifact_id, as_of.as_ref(), &headers, None).await
                }
                Err(e) => Err(e),
            },
            Err(e) => Err(ApiError::validation(format!(
                "the query string is not this operation's shape: {e}"
            ))),
        };
        finish(&rid, result)
    }

    /// `GET /v1/memories/{artifact_id}` (http-api.md get). Get resolves no
    /// workspace, so an `X-OML-Workarea` sent with it is refused, not
    /// ignored, and names no successor (ADR-0025 d13, ADR-0039 d7).
    /// A read's `feedback` member, checked and queued (ADR-0054 d6); the
    /// read it rides on runs only when this answers.
    pub(crate) async fn feedback_inner(
        st: &Self,
        headers: &HeaderMap,
        connection: Option<&Caller>,
        feedback: &Value,
    ) -> Result<Response, ApiError> {
        let acting = acting(headers, connection)?;
        let feedback = usage::parse_feedback(feedback)?;
        st.app
            .accept_feedback(acting.bearer(), &feedback)
            .await
            .map_err(|e| map_app_error(e, ErrorContext::Write))?;
        Ok(json_response(StatusCode::OK, &json!({})))
    }

    async fn get_memory_inner(
        st: &Self,
        artifact_id: &str,
        as_of: Option<&EventTime>,
        headers: &HeaderMap,
        connection: Option<&Caller>,
    ) -> Result<Response, ApiError> {
        let acting = acting(headers, connection)?;
        if headers.contains_key(WORKAREA_HEADER) {
            return Err(ApiError::validation(
                "X-OML-Workarea is refused on get: get resolves no workspace",
            )
            .with_details(json!({ "field": "X-OML-Workarea" })));
        }
        // Ids are opaque; one that can name no row is absent (access.not_found).
        let id = Uuid::parse_str(artifact_id).map_err(|_| ApiError::not_found())?;
        let memory = st
            .app
            .get_memory_as_of(acting.bearer(), id, as_of)
            .await
            .map_err(|e| map_app_error(e, ErrorContext::Write))?;
        Ok(json_response(StatusCode::OK, &memory_json(&memory, true)))
    }

    async fn recall(State(st): State<Self>, rid: Rid, headers: HeaderMap, body: Bytes) -> Response {
        finish(&rid, Self::recall_inner(&st, &headers, &body, None).await)
    }

    async fn recall_inner(
        st: &Self,
        headers: &HeaderMap,
        body: &Bytes,
        connection: Option<&Caller>,
    ) -> Result<Response, ApiError> {
        // Read-shaped POST: no Idempotency-Key (http-api.md idempotency).
        let acting = acting(headers, connection)?;
        refuse_workarea_header(headers, "/workspace")?;
        // The body is closed: a field the server does not serve is refused,
        // never dropped (ADR-0025 d16), and a v0.3.0 spelling names its
        // successor (ADR-0039 d7).
        let req: RecallBody = parse_json_renamed(headers, body, |body| {
            refuse_renamed(
                body,
                "",
                &[
                    ("include_bodies", "include_text"),
                    ("include_own_held", "include_unreviewed"),
                ],
            )
        })?;
        let k = req.k.unwrap_or(8);
        if !(1..=100).contains(&k) {
            return Err(ApiError::validation("k must be between 1 and 100"));
        }
        // The vocabulary filter is unbuilt: refused by name, never answered
        // unfiltered (retrieval.md; ADR-0025 d16).
        if req.terms.is_some() {
            return Err(ApiError::validation(
                "terms on recall is not built: the vocabulary filter is refused, never ignored",
            ));
        }
        if req.expand_terms.is_some() {
            return Err(ApiError::validation(
                "expand_terms on recall is not built: the vocabulary filter is refused, never ignored",
            ));
        }
        let kinds = parse_hit_kinds(req.kinds.as_deref())?;
        // A budget is an integer ≥ 1, and one RFC 8785 digests exactly: an
        // integer above 2^53 − 1 has no exact I-JSON form (retrieval.md, the
        // read log; ADR-0025 d7, d9).
        if req
            .max_tokens
            .is_some_and(|m| !(1..=MAX_CHAIN_INTEGER).contains(&m))
        {
            return Err(ApiError::validation(
                "max_tokens must be an integer between 1 and 2^53 - 1",
            ));
        }
        let include_text = req.include_text.unwrap_or(true);
        let match_mode = match req.match_mode.as_deref() {
            None | Some("any") => MatchMode::Any,
            Some("all") => MatchMode::All,
            Some(other) => {
                return Err(ApiError::validation(format!(
                    "match must be any or all, not {other:?}"
                ))
                .with_details(json!({ "field": "/match" })));
            }
        };
        let workspace = optional_reference("/workspace", req.workspace.as_deref())?;
        let sources = parse_sources(req.sources.as_ref())?;
        // Feedback on the key's last recall rides this one: refused by its
        // field before the recall runs, never changing what it answers
        // (ADR-0054 d6).
        if let Some(feedback) = &req.feedback {
            Self::feedback_inner(st, headers, connection, feedback).await?;
        }
        let result = st
            .app
            .recall(
                acting.bearer(),
                &RecallRequest {
                    timings: req.timings.unwrap_or(false),
                    query: req.query.clone(),
                    k,
                    workspace,
                    kinds,
                    include_text,
                    // Absent, the scope decides: true inside an in-progress
                    // subtree, false elsewhere (ADR-0030 d4).
                    include_unreviewed: req.include_unreviewed,
                    max_tokens: req.max_tokens,
                    search: req.search.clone(),
                    match_mode,
                    include_expired: req.include_expired.unwrap_or(false),
                    now: req.now.clone(),
                    anchor: anchor_filter(
                        req.anchor_repo.as_deref(),
                        req.anchor_path_prefix.as_deref(),
                        req.origin_kinds.as_deref(),
                        "/",
                    )?,
                    sources,
                    as_of: parse_as_of(req.as_of.as_deref(), "/as_of")?,
                },
            )
            .await
            .map_err(|e| map_app_error(e, ErrorContext::Write))?;
        // Steering items are unranked and carry no score; each hit carries
        // the store's (retrieval.md, the recall-ordering contract).
        let steering: Vec<Value> = result
            .steering
            .iter()
            .map(|m| memory_json(m, include_text))
            .collect();
        let hits: Vec<Value> = result
            .hits
            .iter()
            .map(|hit| {
                let mut value = json!({
                    "memory": recall_hit_memory_json(hit, include_text),
                    // A reranked hit's score is its relevance, printed as set
                    // (ADR-0053 d7).
                    "score": if hit.rerank.is_some() { relevance(hit.score) } else { f64::from(hit.score) },
                    "matched": {
                        "terms": hit.matched,
                        "of": result.terms.len(),
                        "via": hit.via.iter().map(|v| v.as_str()).collect::<Vec<_>>(),
                        "rerank": hit.rerank.map(relevance),
                        "rank_before": hit.rank_before,
                        // The learned sparse tokens that scored the hit,
                        // each with its contribution and whether the
                        // encoder added it (ADR-0052 d17).
                        "tokens": hit.tokens.iter().map(|t| json!({
                            "token": t.token,
                            "weight": f64::from(t.weight),
                            "expanded": t.expanded,
                        })).collect::<Vec<_>>(),
                        "expanded": hit.tokens.iter().filter(|t| t.expanded).map(|t| t.token.as_str()).collect::<Vec<_>>(),
                    },
                });
                // A federated answer's hit says whether its workspace is the
                // scope's or another team's (ADR-0072 d8).
                if let (Some(via), Some(obj)) = (hit.source, value.as_object_mut()) {
                    obj.insert("via".to_owned(), Value::from(via.as_str()));
                }
                // A document's hit names the passage it serves, how many
                // of its other passages matched, and the passage's URI
                // (ADR-0081 d4, d6).
                if let (Some(p), Some(obj)) = (&hit.passage, value.as_object_mut()) {
                    obj.insert(
                        "passage".to_owned(),
                        json!({
                            "fragment": p.fragment,
                            "ordinal": p.ordinal,
                            "start_line": p.start_line,
                            "end_line": p.end_line,
                            "heading_path": p.heading_path,
                        }),
                    );
                    obj.insert("more_passages".to_owned(), Value::from(hit.more_passages));
                    if let Some(uri) = &hit.uri {
                        obj.insert("uri".to_owned(), Value::from(uri.as_str()));
                    }
                }
                value
            })
            .collect();
        // What ran and what the query was read as (ADR-0049 d5, d6); per
        // kind, the candidates before the `k` cut, a lower bound (ADR-0092
        // d4).
        let matched_by_kind: serde_json::Map<String, Value> = result
            .matched_by_kind
            .iter()
            .map(|(kind, n)| (kind.as_str().to_owned(), Value::from(*n)))
            .collect();
        let mut response = json!({
            "recall_id": result.recall_id,
            "steering": steering,
            "hits": hits,
            "query_digest": result.query_digest,
            "search": {
                "pipeline": result.pipeline.as_str(),
                "matched_by_kind": matched_by_kind,
                "match": if match_mode == MatchMode::All { "all" } else { "any" },
                "terms": result.terms,
                // The tenant's default the deployment does not serve names the
                // fallback when both apply: each hit's `matched.of` still
                // shows an any-term match (ADR-0049 d5, d15).
                "fallback": if result.tenant_default_unserved.is_some() {
                    Some("tenant_default_unserved")
                } else {
                    result.fallback.then_some("any_term")
                },
                "did_you_mean": result.did_you_mean,
                "rerank": result.rerank.as_str(),
                "rerank_reason": result.rerank.reason(),
                "floor": result.floor.map(relevance),
                "below_floor": result.below_floor,
                "access": result.access.as_str(),
                "pruned": result.pruned,
                // The date window the query named (proposed ADR-0059 d6).
                "window": result.window.as_ref().map(|w| json!({
                    "from": w.from_us.map(fixed_width),
                    "until": w.until_us.map(fixed_width),
                    "phrase": w.phrase,
                })),
            },
        });
        // A filter that does not name steering serves no steering list and
        // says so, and one naming steering alone ranks nothing (ADR-0092
        // d2).
        if !result.steering_requested
            && let Some(obj) = response.as_object_mut()
        {
            obj.insert("steering".to_owned(), json!("not_requested"));
        }
        if !result.hits_requested
            && let Some(search) = response.get_mut("search").and_then(Value::as_object_mut)
        {
            search.insert("hits".to_owned(), json!("not_requested"));
        }
        // `search.sources` under wide or a list, and `search.widen` on a
        // scope answer whose precomputed signal finds a richer source
        // (ADR-0072 d8; #244).
        if let Some(search) = response.get_mut("search").and_then(Value::as_object_mut) {
            if let Some(report) = &result.sources {
                search.insert("sources".to_owned(), sources_json(report));
            }
            if let Some(widen) = &result.widen {
                search.insert(
                    "widen".to_owned(),
                    json!({
                        "sources": "wide",
                        "candidates": widen.candidates,
                        "matches_at_least": widen.matches_at_least,
                    }),
                );
            }
        }
        // A signal this recall asked for is built off the request, once
        // its answer is composed (ADR-0072 d12, as built by #244).
        if st.app.widen_signals_wanted() {
            let app = Arc::clone(&st.app);
            // One refresh at a time in the process, one build at a time,
            // tenants in turn; a build past its timeout is stopped, counted
            // and marked, and the next goes on.
            tokio::spawn(async move {
                app.refresh_widen_signals_with(tokio::time::sleep).await;
            });
        }
        // The budget object is present if and only if max_tokens was sent
        // (retrieval.md token budgets; ADR-0025 d7).
        if let (Some(budget), Some(obj)) = (&result.budget, response.as_object_mut()) {
            obj.insert("budget".to_owned(), budget_json(budget));
        }
        // The timings block is present if and only if timings was sent
        // true, which only a deployment serving them admits (ADR-0049 d14).
        if req.timings == Some(true)
            && let Some(obj) = response.as_object_mut()
        {
            obj.insert("timings".to_owned(), timings_json(&result.timings));
        }
        Ok(json_response(StatusCode::OK, &response))
    }

    /// `GET /v1/guardrails`: the applicable guardrail set at the scope node,
    /// the query's `workspace` or the key's default, under the key's reader
    /// access and the `guardrail_scope` its issuance set (proposed ADR-0037
    /// d4, d5, d7). The query takes `workspace` alone: a scope, or any other
    /// parameter, is refused naming it, so nothing the client sends changes
    /// the scope (d4, "never on the client").
    async fn guardrails(
        State(st): State<Self>,
        rid: Rid,
        query: Result<Query<Vec<(String, String)>>, QueryRejection>,
        headers: HeaderMap,
    ) -> Response {
        let result = match query {
            Ok(Query(params)) => Self::guardrails_inner(&st, &params, &headers, None).await,
            Err(e) => Err(ApiError::validation(format!(
                "the query string is not this operation's shape: {e}"
            ))),
        };
        finish(&rid, result)
    }

    pub(crate) async fn guardrails_inner(
        st: &Self,
        params: &[(String, String)],
        headers: &HeaderMap,
        connection: Option<&Caller>,
    ) -> Result<Response, ApiError> {
        let acting = acting(headers, connection)?;
        refuse_workarea_header(headers, "workspace")?;
        let mut workspace = None;
        let mut include_own_held = None;
        for (name, value) in params {
            match name.as_str() {
                "workspace" if workspace.is_none() => {
                    workspace = Some(reference("workspace", value)?)
                }
                "include_own_held" if include_own_held.is_none() => {
                    include_own_held = Some(match value.as_str() {
                        "true" => true,
                        "false" => false,
                        _ => {
                            return Err(ApiError::validation("include_own_held is true or false")
                                .with_details(json!({ "field": "include_own_held" })));
                        }
                    });
                }
                "workspace" | "include_own_held" => {
                    return Err(ApiError::validation(format!(
                        "the query parameter {name} is given more than once"
                    )));
                }
                other => {
                    return Err(ApiError::validation(format!(
                        "{other} is not a parameter of this read: it takes workspace and include_own_held alone, and the guardrail scope is the key's, set at issuance"
                    ))
                    .with_details(json!({ "field": other })));
                }
            }
        }
        let set = st
            .app
            .guardrails(
                acting.bearer(),
                &GuardrailRequest {
                    workspace,
                    include_own_held: include_own_held.unwrap_or(false),
                },
            )
            .await
            .map_err(|e| map_app_error(e, ErrorContext::Write))?;
        Ok(json_response(StatusCode::OK, &guardrail_set_json(&set)))
    }

    /// `GET /v1/skills`: one page of the skills offered at the scope node,
    /// the query's `workspace` or the key's default, under the key's reader
    /// access and its `guardrail_scope`, without bodies (ADR-0080 d4, d11).
    /// The query takes `workspace`, `include_own_held` and `cursor`; any
    /// other parameter is refused naming it, so nothing the client sends
    /// widens the scope.
    async fn skills(
        State(st): State<Self>,
        rid: Rid,
        query: Result<Query<Vec<(String, String)>>, QueryRejection>,
        headers: HeaderMap,
    ) -> Response {
        let result = match query {
            Ok(Query(params)) => Self::skills_inner(&st, &params, &headers, None)
                .await
                .map(|set| json_response(StatusCode::OK, &skill_set_json(&set))),
            Err(e) => Err(ApiError::validation(format!(
                "the query string is not this operation's shape: {e}"
            ))),
        };
        finish(&rid, result)
    }

    /// The skill read behind `GET /v1/skills`, which the MCP prompts and
    /// resources call too, so the set is computed in one place (ADR-0080
    /// d11).
    pub(crate) async fn skills_inner(
        st: &Self,
        params: &[(String, String)],
        headers: &HeaderMap,
        connection: Option<&Caller>,
    ) -> Result<SkillSet, ApiError> {
        let acting = acting(headers, connection)?;
        refuse_workarea_header(headers, "workspace")?;
        let mut workspace = None;
        let mut include_own_held = None;
        let mut cursor = None;
        for (name, value) in params {
            match name.as_str() {
                "workspace" if workspace.is_none() => {
                    workspace = Some(reference("workspace", value)?);
                }
                "include_own_held" if include_own_held.is_none() => {
                    include_own_held = Some(match value.as_str() {
                        "true" => true,
                        "false" => false,
                        _ => {
                            return Err(ApiError::validation("include_own_held is true or false")
                                .with_details(json!({ "field": "include_own_held" })));
                        }
                    });
                }
                "cursor" if cursor.is_none() => cursor = Some(value.clone()),
                "workspace" | "include_own_held" | "cursor" => {
                    return Err(ApiError::validation(format!(
                        "the query parameter {name} is given more than once"
                    )));
                }
                other => {
                    return Err(ApiError::validation(format!(
                        "{other} is not a parameter of this read: it takes workspace, include_own_held and cursor, and the scope is the key's, set at issuance"
                    ))
                    .with_details(json!({ "field": other })));
                }
            }
        }
        st.app
            .skills(
                acting.bearer(),
                &SkillRequest {
                    workspace,
                    include_own_held: include_own_held.unwrap_or(false),
                    cursor,
                },
            )
            .await
            .map_err(|e| map_app_error(e, ErrorContext::Write))
    }

    /// One offered skill with its body, for a prompt or a resource read
    /// (ADR-0080 d6, d7): the caller is the author's own session, so its own
    /// held skills are offered too (d14). `None` answers every name or URI
    /// the key is not offered, alike (d6).
    pub(crate) async fn skill_inner(
        st: &Self,
        headers: &HeaderMap,
        connection: Option<&Caller>,
        read: &oml_app::types::SkillRead,
    ) -> Result<Option<oml_app::types::SkillBody>, ApiError> {
        let acting = acting(headers, connection)?;
        st.app
            .skill(acting.bearer(), None, read)
            .await
            .map_err(|e| map_app_error(e, ErrorContext::Write))
    }

    async fn source_check(
        State(st): State<Self>,
        rid: Rid,
        Path(artifact_id): Path<String>,
        headers: HeaderMap,
        body: Bytes,
    ) -> Response {
        finish(
            &rid,
            Self::source_check_inner(&st, &artifact_id, &headers, &body).await,
        )
    }

    /// `POST /v1/memories/{artifact_id}/source-check`: a journalled
    /// statement that a promoted version's anchored span was compared with
    /// its source at a commit; it answers the version's new `stale` (ADR-0057
    /// d5, d18). The body is closed.
    async fn source_check_inner(
        st: &Self,
        artifact_id: &str,
        headers: &HeaderMap,
        body: &Bytes,
    ) -> Result<Response, ApiError> {
        st.require_writes_open()?;
        let acting = acting(headers, None)?;
        let idem_key = idempotency_key(headers)?;
        let memory_id = Uuid::parse_str(artifact_id).map_err(|_| ApiError::not_found())?;
        let req: SourceCheckBody = parse_json(headers, body)?;
        let result = CheckResult::parse(&req.result).ok_or_else(|| {
            ApiError::validation("result must be fresh, equivalent, moved, changed or removed")
                .with_details(json!({ "field": "/result" }))
        })?;
        let app_req = SourceCheckRequest {
            idempotency_key: idem_key,
            memory_id,
            rev: req.rev,
            result,
            hash: req.hash,
            path: req.path,
            fragment: req.fragment,
        };
        let (receipt, replayed) = retry_chain(|| st.app.source_check(acting.bearer(), &app_req))
            .await
            .map_err(|e| map_app_error(e, ErrorContext::Write))?;
        let check = json!({
            "rev": receipt.rev,
            "at": receipt.at,
            "result": receipt.result,
            "moved_to": receipt.moved_path.as_ref().map(|path| json!({
                "path": path,
                "fragment": receipt.moved_fragment,
            })),
        });
        if !replayed {
            st.traffic.metrics().source_check(result.as_str());
        }
        let stale = CheckResult::parse(&receipt.result).and_then(CheckResult::stale);
        let mut response = json_response(
            StatusCode::OK,
            &json!({
                "artifact_id": receipt.memory_id,
                "stale": stale,
                "source_checked": check,
                "journal_seq": receipt.journal_seq,
            }),
        );
        if replayed {
            response
                .headers_mut()
                .insert("idempotency-replay", HeaderValue::from_static("true"));
        }
        Ok(response)
    }

    async fn withdraw(
        State(st): State<Self>,
        rid: Rid,
        Path(artifact_id): Path<String>,
        headers: HeaderMap,
        body: Bytes,
    ) -> Response {
        finish(
            &rid,
            Self::withdraw_inner(&st, &artifact_id, &headers, &body, None).await,
        )
    }

    /// `POST /v1/memories/{artifact_id}/withdraw`: the author retracts its
    /// own held version, kept as `withdrawn` and out of every review queue
    /// (ADR-0083 d13). The body is closed; an empty body is no reason.
    pub(crate) async fn withdraw_inner(
        st: &Self,
        artifact_id: &str,
        headers: &HeaderMap,
        body: &Bytes,
        connection: Option<&Caller>,
    ) -> Result<Response, ApiError> {
        st.require_writes_open()?;
        let acting = acting(headers, connection)?;
        let idem_key = idempotency_key(headers)?;
        let memory_id = Uuid::parse_str(artifact_id).map_err(|_| ApiError::not_found())?;
        let req: WithdrawBody = if body.is_empty() {
            WithdrawBody::default()
        } else {
            parse_json(headers, body)?
        };
        let app_req = WithdrawRequest {
            idempotency_key: idem_key,
            memory_id,
            reason: req.reason,
        };
        let (receipt, replayed) = retry_chain(|| st.app.withdraw(acting.bearer(), &app_req))
            .await
            .map_err(|e| map_app_error(e, ErrorContext::Write))?;
        if !replayed {
            st.traffic.metrics().withdrawn();
        }
        let mut response = json_response(
            StatusCode::OK,
            &json!({
                "artifact_id": receipt.memory_id,
                "state": receipt.state,
                "at": receipt.at,
                "journal_seq": receipt.journal_seq,
            }),
        );
        if replayed {
            response
                .headers_mut()
                .insert("idempotency-replay", HeaderValue::from_static("true"));
        }
        Ok(response)
    }

    async fn supersede(
        State(st): State<Self>,
        rid: Rid,
        Path(artifact_id): Path<String>,
        headers: HeaderMap,
        body: Bytes,
    ) -> Response {
        finish(
            &rid,
            // The ring supersedes a target of any kind (ADR-0025 d12).
            Self::supersede_inner(&st, &artifact_id, &headers, &body, false, None).await,
        )
    }

    async fn preview(
        State(st): State<Self>,
        rid: Rid,
        headers: HeaderMap,
        body: Bytes,
    ) -> Response {
        finish(&rid, Self::preview_inner(&st, &headers, &body).await)
    }

    /// `POST /v1/memories/preview` (ADR-0082 d5, d10): submit's body, or
    /// supersede's with `replaces`, decided as capture decides it and never
    /// captured. A refusal of authority is the HTTP error submit or
    /// supersede would answer: no or a bad key and the request rate, read
    /// first, then the verb ceiling and every `access.*` grant refusal, an
    /// unreadable target among them. Every other refusal, the body's shape
    /// included, answers `200` with `would_capture: false` and `refusal` in
    /// the error object's shape, beside what was read before it. No
    /// `Idempotency-Key` is read: preview records and replays nothing.
    async fn preview_inner(
        st: &Self,
        headers: &HeaderMap,
        body: &Bytes,
    ) -> Result<Response, ApiError> {
        let acting = acting(headers, None)?;
        // Authenticated once, here: the rate is charged once (ADR-0079).
        let caller = st
            .app
            .caller(acting.bearer())
            .await
            .map_err(|e| map_app_error(e, ErrorContext::Write))?;
        refuse_workarea_header(headers, "/workspace")?;
        require_json(headers)?;
        refuse_repeated_member(body)?;
        let parsed = (|| {
            let mut value: Value = serde_json::from_slice(body).map_err(not_the_shape)?;
            let replaces = value.as_object_mut().and_then(|o| o.remove("replaces"));
            let rest = Bytes::from(value.to_string());
            match replaces {
                None => Ok(PreviewRequest::Submit(submit_request(
                    headers,
                    &rest,
                    String::new(),
                )?)),
                Some(target) => {
                    // An id that names no row is a target the key cannot
                    // read, as supersede's path answers it.
                    let target_id = target
                        .as_str()
                        .and_then(|t| Uuid::parse_str(t).ok())
                        .ok_or_else(ApiError::not_found)?;
                    Ok(PreviewRequest::Supersede(supersede_request(
                        headers,
                        &rest,
                        String::new(),
                        target_id,
                        false,
                    )?))
                }
            }
        })();
        let req = match parsed {
            Ok(req) => req,
            Err(refusal) if is_authority_refusal(&refusal) => return Err(refusal),
            Err(refusal) => {
                return Ok(json_response(
                    StatusCode::OK,
                    &preview_json(None, Some(&refusal)),
                ));
            }
        };
        let mut preview = st
            .app
            .preview(Bearer::Session(&caller), &req)
            .await
            .map_err(|e| map_app_error(e, ErrorContext::Write))?;
        let refusal = preview
            .refusal
            .take()
            .map(|e| map_app_error(e, ErrorContext::Write));
        let refusal = match refusal {
            Some(r) if is_authority_refusal(&r) => return Err(r),
            other => other,
        };
        Ok(json_response(
            StatusCode::OK,
            &preview_json(Some(&preview), refusal.as_ref()),
        ))
    }

    /// `POST /v1/memories/{artifact_id}/supersede`: a held successor that
    /// names what it replaces; the target stays the tip until ratification
    /// (http-api.md supersede; ADR-0025 d10, d11). The body is closed: a
    /// field the server does not serve is refused, never dropped (d16).
    /// `refuse_vocabulary_target` is set by `oml_write`, whose input
    /// carries no vocabulary fields (d12).
    async fn supersede_inner(
        st: &Self,
        artifact_id: &str,
        headers: &HeaderMap,
        body: &Bytes,
        refuse_vocabulary_target: bool,
        connection: Option<&Caller>,
    ) -> Result<Response, ApiError> {
        st.require_writes_open()?;
        let acting = acting(headers, connection)?;
        refuse_workarea_header(headers, "/workspace")?;
        let idem_key = idempotency_key(headers)?;
        let target_id = Uuid::parse_str(artifact_id).map_err(|_| ApiError::not_found())?;
        let app_req =
            supersede_request(headers, body, idem_key, target_id, refuse_vocabulary_target)?;
        let outcome = retry_chain(|| st.app.supersede(acting.bearer(), &app_req))
            .await
            .map_err(|e| map_app_error(e, ErrorContext::Write))?;
        let r = &outcome.receipt;
        let mut response = json_response(
            StatusCode::ACCEPTED,
            // SubmitAccepted for a supersession: the successor, the version
            // it replaces, and whether it proposes retirement.
            &json!({
                "artifact_id": r.memory_id,
                "claim_key": r.claim_key,
                "version": r.version,
                "state": r.state,
                "workspace_id": r.workspace_id,
                "retirement": r.retirement,
                "replaces": {
                    "artifact_id": r.replaces.artifact_id,
                    "version": r.replaces.version,
                },
                "plaintext_digest": r.body_digest,
                "journal_seq": r.journal_seq,
                "similar": similar_json(&r.similar),
            }),
        );
        if outcome.replayed {
            response
                .headers_mut()
                .insert("idempotency-replay", HeaderValue::from_static("true"));
        }
        Ok(response)
    }

    async fn review_next(
        State(st): State<Self>,
        rid: Rid,
        headers: HeaderMap,
        body: Bytes,
    ) -> Response {
        finish(&rid, Self::review_next_inner(&st, &headers, &body).await)
    }

    async fn review_next_inner(
        st: &Self,
        headers: &HeaderMap,
        body: &Bytes,
    ) -> Result<Response, ApiError> {
        st.require_writes_open()?; // claiming a serve is a side effect
        let acting = acting(headers, None)?;
        let _idem = idempotency_key(headers)?;
        let mut needs = None;
        if !body.is_empty() {
            // The subtree filter is not built: the PoC serves the whole
            // tenant queue, so a `workspace` is refused by name, never
            // ignored, however it is spelled (errors.md `request.validation`;
            // ADR-0026 d4).
            let filter: ReviewNextBody = parse_json(headers, body)?;
            if filter.workspace.is_some() {
                return Err(ApiError::validation(
                    "workspace on POST /v2/review/next is not built: the queue is served whole, \
                     so the filter is refused, never ignored",
                )
                .with_details(json!({ "field": "/workspace" })));
            }
            needs = parse_needs(filter.needs.as_deref(), "/needs")?;
        }
        let served = st
            .app
            .review_next_needing(acting.bearer(), needs)
            .await
            .map_err(|e| map_app_error(e, ErrorContext::Review))?;
        match served {
            None => {
                // 204: nothing in scope waits (openapi.yaml reviewNext).
                let mut response = Response::new(Body::empty());
                *response.status_mut() = StatusCode::NO_CONTENT;
                Ok(response)
            }
            Some(memory) => {
                // A supersession is served with the version it replaces
                // whenever the reviewer can read it — the item's `replaces`
                // says so, under the readability test every read applies —
                // and the serve records that version's digest (ADR-0012 d5;
                // ADR-0025 d3, d10).
                let replaced = match memory.replaces {
                    None => None,
                    Some(r) => match st.app.get_memory(acting.bearer(), r.artifact_id).await {
                        Ok(replaced) => Some(replaced),
                        // Unreadable since the item was served: shown as
                        // the item's own read would show it, not at all.
                        Err(AppError::NotFound) => None,
                        Err(e) => return Err(map_app_error(e, ErrorContext::Review)),
                    },
                };
                let mut serve = json!({
                    // The PoC serve binding is the claimed row itself
                    // (review_queue.held_by_key); the id round-trips the
                    // memory id rather than naming a serve table row.
                    "serve_id": format!("srv_{}", memory.memory.memory_id.simple()),
                    "expires_at": system_event_time_plus(SERVE_TTL_SECS).as_str(),
                    "item": memory_json(&memory, true),
                    "served_digests": {
                        "body": memory.memory.body_digest,
                        "attachments": [],
                    },
                });
                if let (Some(replaced), Some(obj)) = (&replaced, serve.as_object_mut()) {
                    obj.insert("replaces".to_owned(), memory_json(replaced, true));
                    obj["served_digests"]["replaces"] = json!(replaced.memory.body_digest);
                }
                Ok(json_response(StatusCode::OK, &serve))
            }
        }
    }

    async fn review_verdicts(
        State(st): State<Self>,
        rid: Rid,
        headers: HeaderMap,
        body: Bytes,
    ) -> Response {
        finish(
            &rid,
            Self::review_verdicts_inner(&st, &headers, &body).await,
        )
    }

    async fn review_verdicts_inner(
        st: &Self,
        headers: &HeaderMap,
        body: &Bytes,
    ) -> Result<Response, ApiError> {
        st.require_writes_open()?;
        let acting = acting(headers, None)?;
        let idem_key = idempotency_key(headers)?;
        let req: VerdictBody = parse_json(headers, body)?;
        let verdict = match req.verdict.as_str() {
            "approve" => Verdict::Approve,
            "reject" => Verdict::Reject,
            other => {
                return Err(ApiError::validation(format!(
                    "verdict must be approve or reject, not {other:?}"
                )));
            }
        };
        if verdict == Verdict::Reject && req.reason.as_deref().unwrap_or("").is_empty() {
            return Err(ApiError::validation("reason is required to reject"));
        }
        // Omitted, the serve is the reviewer key's one claimed item, resolved
        // only after the idempotency record is looked up (ADR-0039 d10).
        let serve = match req.serve_id.as_deref() {
            None => None,
            Some(serve_id) => Some(NamedServe {
                serve_id: serve_id.to_owned(),
                memory_id: serve_id
                    .strip_prefix("srv_")
                    .and_then(|s| Uuid::parse_str(s).ok())
                    .ok_or_else(|| ApiError::serve_invalid("unknown"))?,
            }),
        };
        let request = VerdictRequest {
            serve,
            verdict,
            reason: req.reason.clone(),
            idempotency_key: idem_key,
            attests_not_source_author: req.attests_not_source_author,
        };
        let outcome = retry_chain(|| st.app.review_verdict(acting.bearer(), &request))
            .await
            .map_err(|e| map_app_error(e, ErrorContext::Review))?;
        let mut response = json_response(
            StatusCode::OK,
            &json!({
                "artifact_id": outcome.memory_id,
                "version": outcome.version,
                "verdict": req.verdict,
                "state": outcome.state.as_str(),
                "ratification_event_id": Value::Null,
                "journal_seq": outcome.journal_seq,
            }),
        );
        if outcome.replayed {
            response
                .headers_mut()
                .insert("idempotency-replay", HeaderValue::from_static("true"));
        }
        Ok(response)
    }

    /// `GET /v2/review/held`: the held rows this person's reviewer key may
    /// judge, with their text, a page at a time (ADR-0055 d2).
    async fn review_held(
        State(st): State<Self>,
        rid: Rid,
        query: Result<Query<Vec<(String, String)>>, QueryRejection>,
        headers: HeaderMap,
    ) -> Response {
        let result = match query {
            Ok(Query(params)) => Self::review_held_inner(&st, &params, &headers).await,
            Err(e) => Err(ApiError::validation(format!(
                "the query string is not this operation's shape: {e}"
            ))),
        };
        finish(&rid, result)
    }

    async fn review_held_inner(
        st: &Self,
        params: &[(String, String)],
        headers: &HeaderMap,
    ) -> Result<Response, ApiError> {
        if let Some((_, ids)) = params.iter().find(|(n, _)| n == "ids") {
            if params.len() > 1 {
                return Err(ApiError::validation(
                    "ids names its rows, so it takes no other query parameter",
                ));
            }
            return Self::review_named_inner(st, ids, headers).await;
        }
        let acting = acting(headers, None)?;
        let mut seen = HashSet::new();
        let mut req = HeldListingRequest {
            limit: HELD_PAGE_DEFAULT,
            ..HeldListingRequest::default()
        };
        for (name, value) in params {
            if !seen.insert(name.as_str()) {
                return Err(ApiError::validation(format!(
                    "the query parameter {name} is given more than once"
                )));
            }
            match name.as_str() {
                "workspace" => req.workspace = Some(reference("workspace", value)?),
                "author_key" => req.author_key = Some(reference("author_key", value)?),
                "claim_key_prefix" => req.claim_key_prefix = Some(value.clone()),
                "needs" => req.needs = parse_needs(Some(value), "needs")?,
                "limit" => req.limit = page_limit(value)?,
                "cursor" => req.cursor = Some(value.clone()),
                other => {
                    return Err(ApiError::validation(format!(
                        "unknown query parameter {other:?}"
                    )));
                }
            }
        }
        let page = st
            .app
            .review_held(acting.bearer(), &req)
            .await
            .map_err(|e| map_app_error(e, ErrorContext::Review))?;
        Ok(json_response(StatusCode::OK, &held_page_json(&page)))
    }

    /// `GET /v2/review/held?ids=`: each named row as the held listing
    /// serves it while it is still held and still the caller's to judge,
    /// else `null`, in the order named; the bulk confirmation reads it
    /// (ADR-0055 d10; ADR-0070 d5). A row the caller cannot judge is
    /// `null`, never named otherwise.
    async fn review_named_inner(
        st: &Self,
        ids: &str,
        headers: &HeaderMap,
    ) -> Result<Response, ApiError> {
        let acting = acting(headers, None)?;
        let ids: Vec<Uuid> = ids
            .split(',')
            .map(|id| Uuid::parse_str(id.trim()))
            .collect::<Result<_, _>>()
            .map_err(|_| {
                ApiError::validation("ids is a comma-separated list of memory ids")
                    .with_details(json!({ "field": "ids" }))
            })?;
        if ids.is_empty() || ids.len() > oml_app::types::BULK_VERDICT_MAX {
            return Err(ApiError::validation(format!(
                "ids names 1 to {} rows, as one bulk verdict judges",
                oml_app::types::BULK_VERDICT_MAX
            ))
            .with_details(json!({ "field": "ids" })));
        }
        let named = st
            .app
            .review_named(acting.bearer(), &ids)
            .await
            .map_err(|e| map_app_error(e, ErrorContext::Review))?;
        Ok(json_response(
            StatusCode::OK,
            &json!({
                "items": named.iter().map(|(id, served)| json!({
                    "id": id,
                    "item": served.as_ref().map(|m| memory_json(m, true)),
                    // Only a person's verdict counts on an instruction, or on
                    // a successor that replaces one (ADR-0080 d16).
                    "needs_person": served.as_ref().is_some_and(ServedMemory::needs_person),
                })).collect::<Vec<_>>(),
            }),
        ))
    }

    /// `POST /v2/review/verdicts/bulk`: one verdict per named id, each
    /// judged and journalled as a single verdict, answered per item
    /// (ADR-0055 d3, d4).
    async fn review_bulk(
        State(st): State<Self>,
        rid: Rid,
        headers: HeaderMap,
        body: Bytes,
    ) -> Response {
        finish(&rid, Self::review_bulk_inner(&st, &headers, &body).await)
    }

    async fn review_bulk_inner(
        st: &Self,
        headers: &HeaderMap,
        body: &Bytes,
    ) -> Result<Response, ApiError> {
        st.require_writes_open()?;
        let acting = acting(headers, None)?;
        let idem_key = idempotency_key(headers)?;
        let req: BulkBody = parse_json(headers, body)?;
        let verdict = match req.verdict.as_str() {
            "approve" => Verdict::Approve,
            "reject" => Verdict::Reject,
            other => {
                return Err(ApiError::validation(format!(
                    "verdict must be approve or reject, not {other:?}"
                ))
                .with_details(json!({ "field": "/verdict" })));
            }
        };
        let artifact_ids = req
            .artifact_ids
            .iter()
            .map(|id| {
                Uuid::parse_str(id).map_err(|_| {
                    ApiError::validation(format!("artifact_ids holds {id:?}, which is not an id"))
                        .with_details(json!({ "field": "/artifact_ids" }))
                })
            })
            .collect::<Result<Vec<_>, _>>()?;
        let request = BulkVerdictRequest {
            verdict,
            artifact_ids,
            reason: req.reason.clone(),
            idempotency_key: idem_key,
            attests_not_source_author: req.attests_not_source_author,
        };
        let items = st
            .app
            .review_bulk(acting.bearer(), &request)
            .await
            .map_err(|e| map_app_error(e, ErrorContext::Review))?;
        count_bulk(st.traffic.metrics(), &items);
        Ok(json_response(StatusCode::OK, &bulk_json(items)))
    }

    async fn issue_key(
        State(st): State<Self>,
        rid: Rid,
        headers: HeaderMap,
        body: Bytes,
    ) -> Response {
        finish(&rid, Self::issue_key_inner(&st, &headers, &body).await)
    }

    async fn issue_key_inner(
        st: &Self,
        headers: &HeaderMap,
        body: &Bytes,
    ) -> Result<Response, ApiError> {
        st.require_writes_open()?;
        acting(headers, None)?;
        let idem = idempotency_key(headers)?;
        // The body is closed, nested objects included: a field the server
        // does not serve is refused, never dropped (ADR-0025 d16).
        let req: KeyIssueBody = parse_json_renamed(headers, body, key_issue_renamed)?;
        // Every issuance names its key, under the creation grammar, checked
        // with the rest of the body before step 0 of the issuance order
        // (roles-and-keys.md issuance order; ADR-0026 d5, d9).
        let name = required_creation_name("/name", req.name.as_deref())?;
        // A session key issues only as the person's own issuance, bounded
        // to their root (ADR-0070 d2, d5; ADR-0045 d9, d16).
        // `<user>-admin` issues as an admin key does, through the admin
        // builder (ADR-0097 d29).
        if let Some(caller) = session::session_caller()
            && !console::is_admin_session(&caller)
        {
            return Self::issue_key_as_session(st, caller, &req, &name, &idem, body).await;
        }
        // The key's expiry, an RFC 3339 instant, and its own rate; the use
        // case refuses an instant that is not later than now and a rate
        // outside its bound (ADR-0079 d1, d4).
        let expiry = req.expiry.as_deref().map(expiry_instant).transpose()?;
        if req.tenant.is_some() {
            return Err(ApiError::validation(
                "tenant on key issuance (operator first-admin-key path) is outside the PoC slice",
            ));
        }
        let role = parse_role(&req.role)?;
        let used_by = match req.used_by.as_deref() {
            None => None,
            Some("agent") => Some(UsedBy::Agent),
            Some("person") => Some(UsedBy::Person),
            Some("service") => Some(UsedBy::Service),
            Some(other) => {
                return Err(ApiError::validation(format!(
                    "used_by must be agent, person or service, not {other:?}"
                )));
            }
        };
        // Every workspace and crew reference is an id or a name, each
        // refusal naming its JSON Pointer (errors.md; ADR-0026 d3).
        let grants = grant_requests(&req.grants)?;
        let default_workspace =
            optional_reference("/default_workspace", req.default_workspace.as_deref())?;
        let crew = optional_reference("/crew", req.crew.as_deref())?;
        // A user's name, under the creation grammar (ADR-0044 d2).
        let user = req
            .user
            .as_deref()
            .map(|user| creation_name("/user", user))
            .transpose()?;
        let principal = req
            .principal
            .clone()
            .or_else(|| req.label.clone())
            .unwrap_or_else(|| "unnamed".to_owned());
        let issue = IssueKeyRequest {
            role,
            name,
            principal,
            used_by,
            default_workspace,
            crew,
            grants,
            connect_code: req.connect_code,
            user,
            guardrail_scope: parse_guardrail_scope(req.guardrail_scope.as_deref())?,
            profile: parse_profile(req.profile.as_deref())?,
            expiry,
            requests_per_minute: req.requests_per_minute,
            // The person an admin key belongs to (ADR-0097 d21).
            person: req
                .person
                .as_deref()
                .map(|p| creation_name("/person", p))
                .transpose()?,
            create_workspaces: new_workspaces(&req.create_workspaces)?,
            binding: req.binding.as_ref().map(parse_binding).transpose()?,
        };
        // A resubmission under the same key and body replays the answer
        // without the value or the connect code, which are shown once, and
        // issues nothing again; the key is claimed before the issuance, so
        // a process stopping between the two never lets the resubmission
        // issue a second key (ADR-0031 d7; #127, #233).
        // The act runs as the caller this request just resolved, so the
        // request costs one of its key's rate, not two (#253).
        let caller = Arc::new(st.console_caller(headers).await?);
        let acting: Acting<'static> = Acting::Session(caller.clone());
        let digest = console::act_digest("", body);
        let claim = match st.claim(&caller, "keys.issue", &idem, &digest).await? {
            console::Claimed::Replayed(replayed) => return Ok(replayed),
            console::Claimed::Act(claim) => claim,
        };
        let label = req.label.clone();
        let reason = req.reason.clone();
        let timebox = req.timebox;
        let st = st.clone();
        claim
            .run(async move {
                let issued = retry_chain(|| async {
                    if timebox {
                        st.app
                            .issue_timeboxed_key(acting.bearer(), &issue, reason.as_deref())
                            .await
                    } else {
                        st.app
                            .issue_key_with_reason(acting.bearer(), &issue, reason.as_deref())
                            .await
                    }
                })
                .await
                .map_err(|e| console::ActFailure::first(map_app_error(e, ErrorContext::Write)))?;
                let answer = key_issued_json(&issued, label.as_deref());
                let kept = console::without_secrets(&answer);
                Ok(console::Acted {
                    status: StatusCode::CREATED,
                    answer,
                    kept,
                })
            })
            .await
    }

    async fn deny_key(
        State(st): State<Self>,
        rid: Rid,
        Path(key_id): Path<String>,
        headers: HeaderMap,
        body: Bytes,
    ) -> Response {
        finish(
            &rid,
            Self::deny_key_inner(&st, &key_id, &headers, &body).await,
        )
    }

    /// `POST /v2/keys/{key}/denials`: one journalled `key.denied`, its
    /// epoch its own seq, the key and the node each by id or name
    /// (http-api.md keys, grants, denials; ADR-0025 d2; ADR-0026 d4).
    async fn deny_key_inner(
        st: &Self,
        key_id: &str,
        headers: &HeaderMap,
        body: &Bytes,
    ) -> Result<Response, ApiError> {
        st.require_writes_open()?;
        let acting = acting(headers, None)?;
        let idem = idempotency_key(headers)?;
        let key = reference("key", key_id)?;
        let req: DenialBody = parse_json_renamed(headers, body, |body| {
            refuse_renamed(body, "", &[("workarea_node_id", "workspace")])
        })?;
        let node = reference("/workspace", &req.workspace)?;
        // A session key cuts off one key on universe, as the pages do
        // (ADR-0070 d5; ADR-0045 d9, d13).
        let reason = req.reason.as_deref();
        if let Some(caller) = session::session_caller() {
            return Self::cut_off_as_session(st, caller, &key, &node, &idem, key_id, body, reason)
                .await;
        }
        let denial = retry_chain(|| {
            st.app
                .deny_key_with_reason(acting.bearer(), key.clone(), node.clone(), reason)
        })
        .await
        .map_err(|e| map_app_error(e, ErrorContext::Write))?;
        Ok(json_response(StatusCode::CREATED, &denial_json(&denial)))
    }

    async fn rotate_key(
        State(st): State<Self>,
        rid: Rid,
        Path(key_id): Path<String>,
        headers: HeaderMap,
        body: Bytes,
    ) -> Response {
        finish(
            &rid,
            Self::rotate_key_inner(&st, &key_id, &headers, &body).await,
        )
    }

    /// `POST /v2/keys/{key}/rotate {grace_seconds?}` (ADR-0096 d13): a new
    /// value, answered once as `value` with `rotated_at` and, with a grace,
    /// `previous_valid_until`. The `Idempotency-Key` is claimed for the
    /// caller before the rotation, so a resubmission replays the answer
    /// without the value and rotates nothing again, as an issuance does.
    async fn rotate_key_inner(
        st: &Self,
        key_id: &str,
        headers: &HeaderMap,
        body: &Bytes,
    ) -> Result<Response, ApiError> {
        st.require_writes_open()?;
        let idem = idempotency_key(headers)?;
        let key = reference("key", key_id)?;
        let req: RotateBody = if body.is_empty() {
            RotateBody::default()
        } else {
            parse_json(headers, body)?
        };
        let caller = Arc::new(st.console_caller(headers).await?);
        let acting: Acting<'static> = Acting::Session(caller.clone());
        let digest = console::act_digest(key_id, body);
        let claim = match st.claim(&caller, "keys.rotate", &idem, &digest).await? {
            console::Claimed::Replayed(replayed) => return Ok(replayed),
            console::Claimed::Act(claim) => claim,
        };
        let st = st.clone();
        claim
            .run(async move {
                let rotated = retry_chain(|| {
                    st.app.rotate_key_with_reason(
                        acting.bearer(),
                        key.clone(),
                        req.grace_seconds,
                        req.reason.as_deref(),
                    )
                })
                .await
                .map_err(|e| console::ActFailure::first(map_app_error(e, ErrorContext::Write)))?;
                let answer = json!({
                    "key_id": rotated.key.key_id,
                    "name": rotated.key.name.as_ref().map(Name::as_str),
                    "value": rotated.value,
                    "rotated_at": rotated.rotated_at.as_str(),
                    "previous_valid_until": rotated.previous_valid_until.as_ref().map(|t| t.as_str()),
                    "journal_seq": rotated.journal_seq,
                });
                let mut answer = answer;
                // A rotation of another admin's key or a person's key is an
                // admin act; pending, its value authenticates nothing until
                // a second admin person confirms it (ADR-0097 d14).
                if let Some((act_id, state)) = &rotated.admin_act {
                    answer["admin_act"] = json!({ "act_id": act_id, "state": state.as_str() });
                }
                let kept = console::without_secrets(&answer);
                Ok(console::Acted {
                    status: StatusCode::OK,
                    answer,
                    kept,
                })
            })
            .await
    }

    async fn set_key_binding(
        State(st): State<Self>,
        rid: Rid,
        Path(key_id): Path<String>,
        headers: HeaderMap,
        body: Bytes,
    ) -> Response {
        finish(
            &rid,
            Self::set_key_binding_inner(&st, &key_id, &headers, &body).await,
        )
    }

    /// `POST /v2/keys/{key}/binding` (ADR-0085 d7, d12): the key's binding
    /// becomes the one sent, widened by its issuer or its own person,
    /// narrowed by an admin, never by the key itself; one journalled
    /// `key.binding_set`, and the key's binding answered.
    async fn set_key_binding_inner(
        st: &Self,
        key_id: &str,
        headers: &HeaderMap,
        body: &Bytes,
    ) -> Result<Response, ApiError> {
        st.require_writes_open()?;
        let acting = acting(headers, None)?;
        let _idem = idempotency_key(headers)?;
        let key = reference("key", key_id)?;
        let req: KeyBindingBody = parse_json(headers, body)?;
        let binding = parse_binding(&req.binding)?;
        let expected = req.expected.as_ref().map(parse_binding).transpose()?;
        let set = retry_chain(|| {
            st.app.set_key_binding_expecting(
                acting.bearer(),
                key.clone(),
                binding.clone(),
                req.reason.as_deref(),
                expected.as_ref(),
            )
        })
        .await
        .map_err(|e| map_app_error(e, ErrorContext::Write))?;
        Ok(json_response(
            StatusCode::OK,
            &json!({
                "key_id": set.key_id,
                "name": set.name.as_ref().map(Name::as_str),
                "binding": set.binding.to_json(),
            }),
        ))
    }

    async fn set_key_limits(
        State(st): State<Self>,
        rid: Rid,
        Path(key_id): Path<String>,
        headers: HeaderMap,
        body: Bytes,
    ) -> Response {
        finish(
            &rid,
            Self::set_key_limits_inner(&st, &key_id, &headers, &body).await,
        )
    }

    /// `POST /v2/keys/{key}/limits`: the key's expiry, its requests per
    /// minute or both, replaced or cleared by an admin key that is not the
    /// key itself; one journalled `key.limits_set`, and the key's limits as
    /// they stand answered (ADR-0079 d5).
    async fn set_key_limits_inner(
        st: &Self,
        key_id: &str,
        headers: &HeaderMap,
        body: &Bytes,
    ) -> Result<Response, ApiError> {
        st.require_writes_open()?;
        let acting = acting(headers, None)?;
        let idem = idempotency_key(headers)?;
        let key = reference("key", key_id)?;
        let req: KeyLimitsBody = parse_json(headers, body)?;
        let change = KeyLimitsChange {
            expiry: req
                .expiry
                .map(|sent| sent.as_deref().map(expiry_instant).transpose())
                .transpose()?,
            requests_per_minute: req.requests_per_minute,
        };
        let reason = req.reason.clone();
        // A raise that waits on a second admin person answers the key as it
        // stands and the act (ADR-0097 d15).
        let limits_json = |st: &Self, (set, act): &(KeyRecord, oml_app::types::AdminActRecord)| {
            json!({
                "key_id": set.key_id,
                "name": set.name.as_ref().map(Name::as_str),
                "expiry": set.expiry.as_ref().map(|at| at.as_str()),
                "expired": st.app.key_expired(set),
                "requests_per_minute": set.requests_per_minute,
                "admin_act": { "act_id": act.act_id, "state": act.state.as_str() },
            })
        };
        // A person's `<user>-admin` session claims the `Idempotency-Key`
        // and replays the recorded answer, so the form's nonce journals one
        // `key.limits_set`; a bearer admin key keeps the unreplayed
        // behaviour (ADR-0096 d4, decided by the operator, 2026-11-24).
        if let Some(caller) = session::session_caller() {
            console::require_admin_session(&caller, "set_key_limits")?;
            let digest = console::act_digest(key_id, body);
            let claim = match st.claim(&caller, "keys.limits", &idem, &digest).await? {
                console::Claimed::Replayed(replayed) => return Ok(replayed),
                console::Claimed::Act(claim) => claim,
            };
            let st = st.clone();
            return claim
                .run(async move {
                    let set = retry_chain(|| {
                        st.app.set_key_limits_with_reason(
                            Bearer::Session(&caller),
                            key.clone(),
                            change.clone(),
                            reason.as_deref(),
                        )
                    })
                    .await
                    .map_err(|e| {
                        console::ActFailure::first(map_app_error(e, ErrorContext::Write))
                    })?;
                    Ok(console::Acted::new(StatusCode::OK, limits_json(&st, &set)))
                })
                .await;
        }
        let set = retry_chain(|| {
            st.app.set_key_limits_with_reason(
                acting.bearer(),
                key.clone(),
                change.clone(),
                reason.as_deref(),
            )
        })
        .await
        .map_err(|e| map_app_error(e, ErrorContext::Write))?;
        Ok(json_response(StatusCode::OK, &limits_json(st, &set)))
    }

    async fn link_key(
        State(st): State<Self>,
        rid: Rid,
        Path(key_id): Path<String>,
        headers: HeaderMap,
        body: Bytes,
    ) -> Response {
        finish(
            &rid,
            Self::link_key_inner(&st, &key_id, &headers, &body).await,
        )
    }

    /// `POST /v2/keys/{key}/link {user, reason}`: an admin key links a live
    /// tenant key a person holds to that person, journalled as the
    /// `link_key` consent act and `key.linked_person`, pending until the
    /// person accepts it (ADR-0085 d16, amended 2026-11-17 and by the
    /// operator's decision of 2026-11-19; ADR-0097 d7, answer 15 of
    /// 2026-11-27).
    async fn link_key_inner(
        st: &Self,
        key_id: &str,
        headers: &HeaderMap,
        body: &Bytes,
    ) -> Result<Response, ApiError> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct LinkBody {
            user: String,
            // Required: a link is a consent admin act (ADR-0097 d7, d26;
            // amendment of 2026-11-27, answer 15).
            reason: Option<String>,
        }
        st.require_writes_open()?;
        let acting = acting(headers, None)?;
        idempotency_key(headers)?;
        let key = reference("key", key_id)?;
        let req: LinkBody = parse_json(headers, body)?;
        let user = Name::parse(&req.user).map_err(|_| {
            ApiError::validation("user is a user's name").with_details(json!({ "field": "/user" }))
        })?;
        let linked = retry_chain(|| {
            st.app
                .link_key_to_person(acting.bearer(), key.clone(), &user, req.reason.as_deref())
        })
        .await
        .map_err(|e| map_app_error(e, ErrorContext::Write))?;
        Ok(json_response(
            StatusCode::OK,
            &linked_key_json(&linked, Some(&user), true),
        ))
    }

    async fn unlink_key(
        State(st): State<Self>,
        rid: Rid,
        Path(key_id): Path<String>,
        headers: HeaderMap,
    ) -> Response {
        finish(&rid, Self::unlink_key_inner(&st, &key_id, &headers).await)
    }

    /// `POST /v2/keys/{key}/unlink`: an admin key ends a key's link,
    /// journalled as `key.unlinked_person` (ADR-0085 d16).
    async fn unlink_key_inner(
        st: &Self,
        key_id: &str,
        headers: &HeaderMap,
    ) -> Result<Response, ApiError> {
        st.require_writes_open()?;
        let acting = acting(headers, None)?;
        idempotency_key(headers)?;
        let key = reference("key", key_id)?;
        let unlinked = retry_chain(|| st.app.unlink_key_from_person(acting.bearer(), key.clone()))
            .await
            .map_err(|e| map_app_error(e, ErrorContext::Write))?;
        Ok(json_response(
            StatusCode::OK,
            &linked_key_json(&unlinked, None, false),
        ))
    }

    async fn accept_key_link(
        State(st): State<Self>,
        rid: Rid,
        Path(key_id): Path<String>,
        headers: HeaderMap,
    ) -> Response {
        finish(
            &rid,
            Self::accept_key_link_inner(&st, &key_id, &headers).await,
        )
    }

    /// `POST /v2/keys/{key}/accept_link`: the person a pending link names
    /// accepts it from their own console session, journalled as
    /// `key.link_accepted` (ADR-0085 d16, the operator's decision of
    /// 2026-11-19).
    async fn accept_key_link_inner(
        st: &Self,
        key_id: &str,
        headers: &HeaderMap,
    ) -> Result<Response, ApiError> {
        st.require_writes_open()?;
        let acting = acting(headers, None)?;
        idempotency_key(headers)?;
        let key = reference("key", key_id)?;
        let (accepted, user) = retry_chain(|| st.app.accept_key_link(acting.bearer(), key.clone()))
            .await
            .map_err(|e| map_app_error(e, ErrorContext::Write))?;
        Ok(json_response(
            StatusCode::OK,
            &linked_key_json(&accepted, Some(&user), false),
        ))
    }

    async fn create_workspace(
        State(st): State<Self>,
        rid: Rid,
        headers: HeaderMap,
        body: Bytes,
    ) -> Response {
        finish(
            &rid,
            Self::create_workspace_inner(&st, &headers, &body, None, false).await,
        )
    }

    /// `POST /v2/workspaces`, and `oml_write`'s `create_workspace` mode with
    /// `own_root_only`: the app's agent create, which admits a contributor
    /// user key alone (ADR-0095 d3). `connection` is the MCP connection
    /// whose access token presented the request.
    pub(crate) async fn create_workspace_inner(
        st: &Self,
        headers: &HeaderMap,
        body: &Bytes,
        connection: Option<&Caller>,
        own_root_only: bool,
    ) -> Result<Response, ApiError> {
        st.require_writes_open()?;
        acting(headers, connection)?;
        let idem = idempotency_key(headers)?;
        let req: WorkspaceCreateBody = parse_json_renamed(headers, body, |body| {
            refuse_renamed(body, "", &[("parent_id", "parent")])
        })?;
        // A resubmission under the same key answers the recorded creation
        // and creates nothing again (ADR-0070 d3 layer 4).
        // The act runs as the caller this request just resolved, so the
        // request costs one of its key's rate, not two (#253).
        let caller = Arc::new(st.acting_caller(headers, connection).await?);
        let acting: Acting<'static> = Acting::Session(caller.clone());
        let digest = console::act_digest("", body);
        let claim = match st
            .claim(&caller, "workspace.create", &idem, &digest)
            .await?
        {
            console::Claimed::Replayed(replayed) => return Ok(replayed),
            console::Claimed::Act(claim) => claim,
        };
        if req.prefix.is_some() {
            return Err(ApiError::validation(
                "prefix (vocabulary workspaces, ADR-0021) is outside the PoC slice",
            ));
        }
        let parent = optional_reference("/parent", req.parent.as_deref())?;
        let name = creation_name("/name", &req.name)?;
        // A crew record's id or name (ADR-0026 d8).
        let crew = optional_reference("/crew", req.crew.as_deref())?;
        let st = st.clone();
        claim
            .run(async move {
                let reason = req.reason.as_deref();
                let created = retry_chain(|| async {
                    if own_root_only {
                        st.app
                            .create_own_workspace(acting.bearer(), &name, parent.clone(), reason)
                            .await
                    } else {
                        st.app
                            .create_workspace_with_reason(
                                acting.bearer(),
                                &name,
                                parent.clone(),
                                crew.clone(),
                                reason,
                            )
                            .await
                    }
                })
                .await
                .map_err(|e| console::ActFailure::first(map_app_error(e, ErrorContext::Write)))?;
                // The path derived from the parent names and the crew record
                // as stored, as the workspace read serves them (ADR-0025 d14;
                // ADR-0026 d8).
                let mut response = workspace_json(
                    &created.workspace,
                    &created.path,
                    created.crew.as_ref(),
                    &oml_app::types::PublicFlag::default(),
                );
                if let Some(obj) = response.as_object_mut() {
                    obj.insert("created_at".to_owned(), json!(system_event_time().as_str()));
                }
                Ok(console::Acted::new(StatusCode::CREATED, response))
            })
            .await
    }

    async fn get_workspace(
        State(st): State<Self>,
        rid: Rid,
        Path(workspace_id): Path<String>,
        headers: HeaderMap,
    ) -> Response {
        finish(
            &rid,
            Self::get_workspace_inner(&st, Some(&workspace_id), &headers, None).await,
        )
    }

    /// `GET /v2/workspaces/{workspace}`: the node and the calling key's
    /// view of it in one call, at reader effective access, or for an admin
    /// key its structure by its key role, and otherwise `access.not_found`
    /// (http-api.md workspaces; ADR-0025 d14; ADR-0026 d15). `None` is
    /// the MCP facade's omitted workspace: the key's default, which the app
    /// resolves after step 1 of the refusal order (mcp-plugin.md
    /// `oml_workspace`).
    async fn get_workspace_inner(
        st: &Self,
        workspace_id: Option<&str>,
        headers: &HeaderMap,
        connection: Option<&Caller>,
    ) -> Result<Response, ApiError> {
        let acting = acting(headers, connection)?;
        let node = optional_reference("workspace", workspace_id)?;
        let info = st
            .app
            .workspace_info(acting.bearer(), node)
            .await
            .map_err(|e| map_app_error(e, ErrorContext::Write))?;
        Ok(json_response(StatusCode::OK, &workspace_view_json(&info)))
    }

    async fn propose_transition(
        State(st): State<Self>,
        rid: Rid,
        Path(workspace): Path<String>,
        headers: HeaderMap,
        body: Bytes,
    ) -> Response {
        finish(
            &rid,
            Self::propose_transition_inner(&st, &workspace, &headers, &body, None).await,
        )
    }

    /// `POST /v2/workspaces/{workspace}/transitions`: a forward step proposed,
    /// `202` and pending until a second identity ratifies it; `to` is
    /// `protected` or `frozen`, anything else `request.validation`
    /// naming `/to` (http-api.md workspaces; ADR-0009 d3; ADR-0046 d3).
    pub(crate) async fn propose_transition_inner(
        st: &Self,
        workspace: &str,
        headers: &HeaderMap,
        body: &Bytes,
        connection: Option<&Caller>,
    ) -> Result<Response, ApiError> {
        st.require_writes_open()?;
        acting(headers, connection)?;
        let idem = idempotency_key(headers)?;
        let node = reference("workspace", workspace)?;
        let req: TransitionBody = parse_json(headers, body)?;
        // A resubmission under the same key answers the recorded proposal
        // and proposes nothing again (ADR-0070 d3 layer 4).
        // The act runs as the caller this request just resolved, so the
        // request costs one of its key's rate, not two (#253).
        let caller = Arc::new(st.acting_caller(headers, connection).await?);
        let acting: Acting<'static> = Acting::Session(caller.clone());
        let digest = console::act_digest(workspace, body);
        let claim = match st
            .claim(&caller, "workspace.transition", &idem, &digest)
            .await?
        {
            console::Claimed::Replayed(replayed) => return Ok(replayed),
            console::Claimed::Act(claim) => claim,
        };
        let to = match req.to.as_str() {
            "protected" => WorkspaceStatus::Protected,
            "frozen" => WorkspaceStatus::Frozen,
            other => {
                return Err(ApiError::validation(format!(
                    "to must be protected or frozen, not {other:?}: the ladder moves forward only"
                ))
                .with_details(json!({ "field": "/to" })));
            }
        };
        let st = st.clone();
        claim
            .run(async move {
                let reason = req.reason.as_deref();
                let proposal = retry_chain(|| {
                    st.app
                        .propose_transition_with_reason(acting.bearer(), node.clone(), to, reason)
                })
                .await
                .map_err(|e| console::ActFailure::first(map_app_error(e, ErrorContext::Write)))?;
                Ok(console::Acted::new(
                    StatusCode::ACCEPTED,
                    json!({
                        "transition_id": proposal.transition_id,
                        "workspace_id": proposal.workspace_id,
                        "from": proposal.from.as_str(),
                        "to": proposal.to.as_str(),
                        "state": proposal.state.as_str(),
                        "proposed_by_key_id": proposal.proposer_key_id,
                        "ratified_by_key_id": Value::Null,
                        "proposed_at": proposal.proposed_at.as_str(),
                    }),
                ))
            })
            .await
    }

    async fn ratify_transition(
        State(st): State<Self>,
        rid: Rid,
        Path((workspace, transition_id)): Path<(String, String)>,
        headers: HeaderMap,
    ) -> Response {
        finish(
            &rid,
            Self::ratify_transition_inner(&st, &workspace, &transition_id, &headers).await,
        )
    }

    /// `POST /v2/workspaces/{workspace}/transitions/{transition_id}/ratify`: a
    /// second, non-proposing reviewer or admin ratifies, and the node takes
    /// the proposal's `to` (http-api.md workspaces; ADR-0009 d3).
    async fn ratify_transition_inner(
        st: &Self,
        workspace: &str,
        transition_id: &str,
        headers: &HeaderMap,
    ) -> Result<Response, ApiError> {
        st.require_writes_open()?;
        acting(headers, None)?;
        let idem = idempotency_key(headers)?;
        let node = reference("workspace", workspace)?;
        let transition_id = Uuid::parse_str(transition_id).map_err(|_| {
            ApiError::validation(format!("transition_id {transition_id:?} is not an id"))
                .with_details(json!({ "field": "transition_id" }))
        })?;
        // The act runs as the caller this request just resolved, so the
        // request costs one of its key's rate, not two (#253).
        let caller = Arc::new(st.console_caller(headers).await?);
        let acting: Acting<'static> = Acting::Session(caller.clone());
        let digest = console::act_digest(workspace, &Bytes::from(transition_id.to_string()));
        let claim = match st
            .claim(&caller, "workspace.ratify", &idem, &digest)
            .await?
        {
            console::Claimed::Replayed(replayed) => return Ok(replayed),
            console::Claimed::Act(claim) => claim,
        };
        let st = st.clone();
        claim
            .run(async move {
                let ratified = retry_chain(|| {
                    st.app
                        .ratify_transition(acting.bearer(), node.clone(), transition_id)
                })
                .await
                .map_err(|e| console::ActFailure::first(map_app_error(e, ErrorContext::Review)))?;
                let from = match ratified.status {
                    WorkspaceStatus::Frozen => WorkspaceStatus::Protected,
                    _ => WorkspaceStatus::Development,
                };
                Ok(console::Acted::new(
                    StatusCode::OK,
                    json!({
                        "transition_id": transition_id,
                        "workspace_id": ratified.workspace_id,
                        "from": from.as_str(),
                        "to": ratified.status.as_str(),
                        "state": "ratified",
                        "proposed_by_key_id": Value::Null,
                        "ratified_by_key_id": Value::Null,
                    }),
                ))
            })
            .await
    }

    /// `POST /v2/workspaces/{workspace}/transitions/{transition_id}/withdraw`,
    /// operation `withdrawTransition` (ADR-0009 d3 as ADR-0086 F1-1 amends
    /// it): the proposer's person ends a pending move.
    async fn withdraw_transition(
        State(st): State<Self>,
        rid: Rid,
        Path((workspace, transition_id)): Path<(String, String)>,
        headers: HeaderMap,
    ) -> Response {
        finish(
            &rid,
            Self::end_transition_inner(&st, &workspace, &transition_id, &headers, false).await,
        )
    }

    /// `POST /v2/workspaces/{workspace}/transitions/{transition_id}/reject`,
    /// operation `rejectTransition` (ADR-0086 F1-1): another person's
    /// reviewer key ends a pending move.
    async fn reject_transition(
        State(st): State<Self>,
        rid: Rid,
        Path((workspace, transition_id)): Path<(String, String)>,
        headers: HeaderMap,
    ) -> Response {
        finish(
            &rid,
            Self::end_transition_inner(&st, &workspace, &transition_id, &headers, true).await,
        )
    }

    /// A withdrawal or a rejection: one act per `Idempotency-Key`, as the
    /// ratification is, so a resubmission answers the recorded end (ADR-0070
    /// d3 layer 4).
    async fn end_transition_inner(
        st: &Self,
        workspace: &str,
        transition_id: &str,
        headers: &HeaderMap,
        reject: bool,
    ) -> Result<Response, ApiError> {
        st.require_writes_open()?;
        acting(headers, None)?;
        let idem = idempotency_key(headers)?;
        let node = reference("workspace", workspace)?;
        let transition_id = Uuid::parse_str(transition_id).map_err(|_| {
            ApiError::validation(format!("transition_id {transition_id:?} is not an id"))
                .with_details(json!({ "field": "transition_id" }))
        })?;
        let caller = Arc::new(st.console_caller(headers).await?);
        let acting: Acting<'static> = Acting::Session(caller.clone());
        let (act, route) = if reject {
            ("workspace.transition_reject", "reject")
        } else {
            ("workspace.transition_withdraw", "withdraw")
        };
        let digest = console::act_digest(
            &format!("{workspace}/{route}"),
            &Bytes::from(transition_id.to_string()),
        );
        let claim = match st.claim(&caller, act, &idem, &digest).await? {
            console::Claimed::Replayed(replayed) => return Ok(replayed),
            console::Claimed::Act(claim) => claim,
        };
        let st = st.clone();
        claim
            .run(async move {
                let ended = retry_chain(|| async {
                    if reject {
                        st.app
                            .reject_transition(acting.bearer(), node.clone(), transition_id)
                            .await
                    } else {
                        st.app
                            .withdraw_transition(acting.bearer(), node.clone(), transition_id)
                            .await
                    }
                })
                .await
                .map_err(|e| console::ActFailure::first(map_app_error(e, ErrorContext::Review)))?;
                Ok(console::Acted::new(
                    StatusCode::OK,
                    json!({
                        "transition_id": ended.transition_id,
                        "workspace_id": ended.workspace_id,
                        "from": ended.from.as_str(),
                        "to": ended.to.as_str(),
                        "state": ended.state.as_str(),
                        "proposed_by_key_id": Value::Null,
                        "ratified_by_key_id": Value::Null,
                        "proposed_at": ended.proposed_at.as_str(),
                    }),
                ))
            })
            .await
    }

    async fn list_edges(
        State(st): State<Self>,
        rid: Rid,
        query: Result<Query<Vec<(String, String)>>, QueryRejection>,
        headers: HeaderMap,
    ) -> Response {
        let result = match query {
            Ok(Query(params)) => Self::list_edges_inner(&st, &params, &headers).await,
            Err(e) => Err(ApiError::validation(format!(
                "the query string is not this operation's shape: {e}"
            ))),
        };
        finish(&rid, result)
    }

    /// `GET /v2/edges?kind=…`: one page of one kind's edges, pending and
    /// ratified, newest first. `kind=claim` takes `workspace_id` as a subtree
    /// filter and `artifact_id`; `kind=brief` takes `workspace_id`, required,
    /// the workspace whose brief edges are read (http-api.md edges; ADR-0046
    /// d4, d7). `kind=workspace` is designed and refused.
    async fn list_edges_inner(
        st: &Self,
        params: &[(String, String)],
        headers: &HeaderMap,
    ) -> Result<Response, ApiError> {
        // A person's session reads a brief's edges as the workspace page's
        // Brief kind does (ADR-0096); claim edges keep the key value.
        let acting = acting(headers, None)?;
        let mut seen = HashSet::new();
        let (mut kind, mut workspace, mut artifact, mut cursor) = (None, None, None, None);
        let mut limit = PAGE_LIMIT_DEFAULT;
        for (name, value) in params {
            if !seen.insert(name.as_str()) {
                return Err(ApiError::validation(format!(
                    "the query parameter {name} is given more than once"
                )));
            }
            match name.as_str() {
                "kind" => kind = Some(value.as_str()),
                "workspace_id" => workspace = Some(reference("workspace_id", value)?),
                "artifact_id" => {
                    artifact = Some(Uuid::parse_str(value).map_err(|_| {
                        ApiError::validation(format!("artifact_id {value:?} is not an id"))
                            .with_details(json!({ "field": "artifact_id" }))
                    })?);
                }
                "limit" => limit = page_limit(value)?,
                "cursor" => cursor = Some(value.as_str()),
                other => {
                    return Err(ApiError::validation(format!(
                        "unknown query parameter {other:?}"
                    )));
                }
            }
        }
        let body = match kind {
            Some("claim") => {
                let token = bearer(headers)?;
                let page = st
                    .app
                    .claim_edges(
                        &token,
                        ClaimEdgeQuery {
                            workspace,
                            artifact_id: artifact,
                        },
                        cursor,
                        limit,
                    )
                    .await
                    .map_err(|e| map_app_error(e, ErrorContext::Write))?;
                json!({
                    "items": page.items.iter().map(claim_edge_json).collect::<Vec<_>>(),
                    "next_cursor": page.next_cursor,
                })
            }
            Some("brief") => {
                if artifact.is_some() {
                    return Err(ApiError::validation(
                        "artifact_id narrows claim edges only; kind=brief reads one workspace",
                    )
                    .with_details(json!({ "field": "artifact_id" })));
                }
                let workspace = workspace.ok_or_else(|| {
                    ApiError::validation("kind=brief reads one workspace: workspace_id is required")
                        .with_details(json!({ "field": "workspace_id" }))
                })?;
                let page = st
                    .app
                    .brief_edges(acting.bearer(), workspace, cursor, limit)
                    .await
                    .map_err(|e| map_app_error(e, ErrorContext::Write))?;
                json!({
                    "items": page.items.iter().map(listed_brief_edge_json).collect::<Vec<_>>(),
                    "next_cursor": page.next_cursor,
                })
            }
            other => return Err(edge_kind_refused(other)),
        };
        Ok(json_response(StatusCode::OK, &body))
    }

    async fn propose_edge(
        State(st): State<Self>,
        rid: Rid,
        headers: HeaderMap,
        body: Bytes,
    ) -> Response {
        finish(
            &rid,
            Self::propose_edge_inner(&st, &headers, &body, None).await,
        )
    }

    /// `POST /v2/edges`: `kind: claim` `{from_artifact_id, to_artifact_id,
    /// label}` or `kind: brief` `{from_artifact_id, to_workspace_id}`, each
    /// `202` and pending (http-api.md edges; ADR-0046 d4, d7).
    pub(crate) async fn propose_edge_inner(
        st: &Self,
        headers: &HeaderMap,
        body: &Bytes,
        connection: Option<&Caller>,
    ) -> Result<Response, ApiError> {
        st.require_writes_open()?;
        // The key value, the MCP connection's caller, which rides in its
        // access token's place (ADR-0031 d11), or a person's session, as
        // ratify resolves it: `<user>-web` proposes for a brief from the
        // memory page (ADR-0095 d6; ADR-0096).
        let acting = acting(headers, connection)?;
        let idem = idempotency_key(headers)?;
        // The kind first, so a designed kind's members are refused as that
        // kind rather than as unknown fields.
        let value: Value = parse_json(headers, body)?;
        match value.get("kind").and_then(Value::as_str) {
            Some("claim" | "brief") => {}
            other => return Err(edge_kind_refused(other)),
        }
        let req: EdgeBody = serde_json::from_value(value).map_err(not_the_shape)?;
        let artifact = |field: &str, value: Option<&str>| {
            value.and_then(|v| Uuid::parse_str(v).ok()).ok_or_else(|| {
                ApiError::validation(format!("{field} is required and must be an id"))
                    .with_details(json!({ "field": field }))
            })
        };
        let from = artifact("/from_artifact_id", req.from_artifact_id.as_deref())?;
        let (status, body) = match req.kind.as_str() {
            "claim" => {
                let to = artifact("/to_artifact_id", req.to_artifact_id.as_deref())?;
                let label = req.label.clone().ok_or_else(|| {
                    ApiError::validation("label is required on a claim edge")
                        .with_details(json!({ "field": "/label" }))
                })?;
                if req.to_workspace_id.is_some() {
                    return Err(
                        ApiError::validation("to_workspace_id belongs to kind brief")
                            .with_details(json!({ "field": "/to_workspace_id" })),
                    );
                }
                if req.reason.is_some() {
                    return Err(ApiError::validation("reason belongs to kind brief")
                        .with_details(json!({ "field": "/reason" })));
                }
                let request = ProposeClaimEdge {
                    from_artifact_id: from,
                    to_artifact_id: to,
                    label,
                };
                // A claim edge is never proposed over MCP (ADR-0095 d7).
                let token = bearer(headers)?;
                let outcome =
                    retry_chain(|| st.app.propose_claim_edge(&token, &request, Some(&idem)))
                        .await
                        .map_err(|e| map_app_error(e, ErrorContext::Write))?;
                (StatusCode::ACCEPTED, claim_edge_json(&outcome.proposal))
            }
            "brief" => {
                if req.to_artifact_id.is_some() || req.label.is_some() {
                    return Err(ApiError::validation(
                        "a brief edge takes from_artifact_id and to_workspace_id alone; its label is brief",
                    )
                    .with_details(json!({
                        "field": if req.label.is_some() { "/label" } else { "/to_artifact_id" }
                    })));
                }
                let workspace = req.to_workspace_id.as_deref().ok_or_else(|| {
                    ApiError::validation("to_workspace_id is required on a brief edge")
                        .with_details(json!({ "field": "/to_workspace_id" }))
                })?;
                let request = ProposeBriefEdge {
                    artifact_id: from,
                    workspace: reference("/to_workspace_id", workspace)?,
                    reason: req.reason.clone(),
                };
                let outcome = retry_chain(|| {
                    st.app
                        .propose_brief_edge(acting.bearer(), &request, Some(&idem))
                })
                .await
                .map_err(|e| map_app_error(e, ErrorContext::Write))?;
                // A replay under the same key answers its record, as every
                // write does, and says so (http-api.md idempotency).
                if outcome.replayed {
                    let mut response =
                        json_response(StatusCode::ACCEPTED, &brief_edge_json(&outcome.proposal));
                    response
                        .headers_mut()
                        .insert("idempotency-replay", HeaderValue::from_static("true"));
                    return Ok(response);
                }
                (StatusCode::ACCEPTED, brief_edge_json(&outcome.proposal))
            }
            other => return Err(edge_kind_refused(Some(other))),
        };
        Ok(json_response(status, &body))
    }

    async fn ratify_edge(
        State(st): State<Self>,
        rid: Rid,
        Path(edge_id): Path<String>,
        headers: HeaderMap,
    ) -> Response {
        finish(&rid, Self::ratify_edge_inner(&st, &edge_id, &headers).await)
    }

    /// `POST /v2/edges/{edge_id}/ratify`: either kind, the kind following
    /// from the id (http-api.md edges; ADR-0039 d9).
    async fn ratify_edge_inner(
        st: &Self,
        edge_id: &str,
        headers: &HeaderMap,
    ) -> Result<Response, ApiError> {
        st.require_writes_open()?;
        // A person's `<user>-review` session ratifies as the To do group's
        // act (ADR-0096 d7); its capacity credential resolves here.
        let acting = acting(headers, None)?;
        let idem = idempotency_key(headers)?;
        let edge_id = Uuid::parse_str(edge_id).map_err(|_| {
            ApiError::validation(format!("edge_id {edge_id:?} is not an id"))
                .with_details(json!({ "field": "edge_id" }))
        })?;
        let ratified = retry_chain(|| st.app.ratify_edge(acting.bearer(), edge_id, Some(&idem)))
            .await
            .map_err(|e| map_app_error(e, ErrorContext::Review))?;
        let body = match ratified {
            EdgeRatification::Claim(r) => claim_edge_json(&r.edge),
            EdgeRatification::Brief(r) => brief_edge_json(&r.edge),
        };
        Ok(json_response(StatusCode::OK, &body))
    }

    async fn workspace_tree(
        State(st): State<Self>,
        rid: Rid,
        Path(workspace_id): Path<String>,
        query: Result<Query<Vec<(String, String)>>, QueryRejection>,
        headers: HeaderMap,
    ) -> Response {
        let result = match query {
            Ok(Query(params)) => {
                Self::workspace_tree_inner(&st, &workspace_id, &params, &headers).await
            }
            Err(e) => Err(ApiError::validation(format!(
                "the query string is not this operation's shape: {e}"
            ))),
        };
        finish(&rid, result)
    }

    /// `GET /v2/workspaces/{workspace}/tree`: one page of the subtree at a
    /// workspace, by id or name, in path order, each node with the `Workspace`
    /// fields the workspace read serves, under a cursor bound to the key: at
    /// reader effective access with every node outside it omitted, or for an
    /// admin key by its key role, structure only, and otherwise
    /// `access.not_found` (http-api.md workspaces and pagination; ADR-0026
    /// d4, d15). Each query parameter at most once, and an unknown one
    /// refused rather than ignored.
    async fn workspace_tree_inner(
        st: &Self,
        workspace_id: &str,
        params: &[(String, String)],
        headers: &HeaderMap,
    ) -> Result<Response, ApiError> {
        let acting = acting(headers, None)?;
        let node = reference("workspace", workspace_id)?;
        // `offers=true` serves the scope's offers beside the counts, so the
        // Atlas reads both in one call (#286); only beside `counts=true`,
        // whose answer has one scope and no page after it.
        let offers = match params.iter().find(|(n, _)| n == "offers") {
            Some((_, v)) if v == "true" => true,
            Some((_, v)) if v == "false" => false,
            Some(_) => {
                return Err(ApiError::validation("offers must be true or false")
                    .with_details(json!({ "field": "offers" })));
            }
            None => false,
        };
        let counted = |(n, _): &&(String, String)| n == "counts" || n == "offers";
        match params.iter().find(|(n, _)| n == "counts") {
            Some((_, v)) if v == "true" => {
                if params.iter().filter(|p| !counted(p)).count() > 0 {
                    return Err(ApiError::validation(
                        "counts=true serves the whole subtree, so it takes no limit or cursor",
                    ));
                }
                return Self::tree_counts(st, node, &acting, offers).await;
            }
            Some((_, v)) if v == "false" => {}
            Some(_) => return Err(ApiError::validation("counts must be true or false")),
            None => {}
        }
        if params.iter().any(|(n, _)| n == "offers") {
            return Err(ApiError::validation(
                "offers serves the scope's offers beside counts=true, and only there",
            )
            .with_details(json!({ "field": "offers" })));
        }
        let params: Vec<(String, String)> = params
            .iter()
            .filter(|(n, _)| n != "counts")
            .cloned()
            .collect();
        let (limit, cursor) = page_params(&params)?;
        let page = st
            .app
            .workspace_tree(acting.bearer(), node, cursor, limit)
            .await
            .map_err(|e| map_app_error(e, ErrorContext::Write))?;
        let items: Vec<Value> = page
            .items
            .iter()
            .map(|n| workspace_json(&n.workspace, &n.path, n.crew.as_ref(), &n.public))
            .collect();
        Ok(json_response(
            StatusCode::OK,
            &json!({ "items": items, "next_cursor": page.next_cursor }),
        ))
    }

    /// `GET /v2/workspaces/{workspace}/tree?counts=true`: the subtree, up to
    /// `REGION_COUNT_MAX` nodes, each with its rows by state as the
    /// caller's merged listing would show them (`with_own`), counted up to
    /// `REGION_COUNT_MAX` rows, and `truncated` when either stopped there;
    /// for the admin key role every row is counted as structure, and no
    /// content is served (ADR-0045 d30; ADR-0070 d5).
    /// With `offers`, the scope's offers too, as `GET
    /// /v2/workspaces/{workspace}/offers` serves them to the caller the tree
    /// resolved, read beside the counts: the offers operation's own reads
    /// and checks, under the request rate this request was charged once
    /// (#286).
    async fn tree_counts(
        st: &Self,
        node: Reference,
        acting: &Acting<'_>,
        offers: bool,
    ) -> Result<Response, ApiError> {
        let caller = st
            .app
            .caller(acting.bearer())
            .await
            .map_err(|e| map_app_error(e, ErrorContext::Write))?;
        let regions = async {
            if caller.key().role == Role::Admin {
                st.app.admin_regions(&caller, Some(node.clone())).await
            } else {
                st.app.user_regions(&caller, Some(node.clone())).await
            }
            .map_err(|e| map_app_error(e, ErrorContext::Write))
        };
        let scope_offers = async {
            if offers {
                st.offers_json(Bearer::Session(&caller), node.clone())
                    .await
                    .map(Some)
            } else {
                Ok(None)
            }
        };
        let (regions, scope_offers) = tokio::join!(regions, scope_offers);
        // The counts first: a scope the tree refuses names no offers.
        let regions = regions?;
        let scope_offers = scope_offers?;
        let items: Vec<Value> = regions
            .regions
            .iter()
            .map(|r| {
                let w = &r.workspace;
                json!({
                    "id": w.workspace_id,
                    "name": w.name.as_str(),
                    "parent_id": w.parent_id,
                    "path": r.path,
                    "status": w.status.as_str(),
                    "user_root": w.user_root,
                    "mode": if w.in_progress { "in_progress" } else { "standard" },
                    // The picker labels a public node (ADR-0098 d9).
                    "public": w.public,
                    "counts": {
                        "promoted": r.approved,
                        "held": r.held,
                        "in_progress": r.in_progress,
                        "other": r.other,
                    },
                })
            })
            .collect();
        let mut body = json!({ "items": items, "next_cursor": null, "truncated": regions.partial });
        if let (Some(offers), Some(obj)) = (scope_offers, body.as_object_mut()) {
            obj.insert("offers".to_owned(), offers);
        }
        Ok(json_response(StatusCode::OK, &body))
    }

    async fn events_tail(
        State(st): State<Self>,
        rid: Rid,
        Query(params): Query<HashMap<String, String>>,
        headers: HeaderMap,
    ) -> Response {
        finish(&rid, Self::events_tail_inner(&st, &params, &headers).await)
    }

    async fn events_tail_inner(
        st: &Self,
        params: &HashMap<String, String>,
        headers: &HeaderMap,
    ) -> Result<Response, ApiError> {
        let acting = acting(headers, None)?;
        refuse_workarea_header(headers, "workspace")?;
        // v0.3.0's spelling keeps its refusal under its real name (ADR-0039
        // d7; ADR-0091 implementation notes).
        if params.contains_key("workarea_id") {
            return Err(ApiError::renamed("workarea_id", "workspace"));
        }
        let after_seq: u64 = match params.get("after_seq") {
            None => 0,
            Some(s) => s
                .parse()
                .map_err(|_| ApiError::validation("after_seq must be a non-negative integer"))?,
        };
        let limit: usize = match params.get("limit") {
            None => PAGE_LIMIT_DEFAULT,
            Some(s) => s
                .parse()
                .ok()
                .filter(|l| (1..=PAGE_LIMIT_MAX).contains(l))
                .ok_or_else(|| {
                    ApiError::validation(format!("limit must be between 1 and {PAGE_LIMIT_MAX}"))
                })?,
        };
        let workspace =
            optional_reference("workspace", params.get("workspace").map(String::as_str))?;
        let page = st
            .app
            .tail_events(acting.bearer(), workspace, after_seq, limit)
            .await
            .map_err(|e| map_app_error(e, ErrorContext::Write))?;
        // head_seq for measuring lag, next_after_seq to resume from, both
        // read in the scan's snapshot (http-api.md events tail; ADR-0025 d15).
        let items: Vec<Value> = page.events.iter().map(event_json).collect();
        Ok(json_response(
            StatusCode::OK,
            &json!({
                "items": items,
                "head_seq": page.head_seq,
                "next_after_seq": page.next_after_seq,
            }),
        ))
    }

    async fn bootstrap_claim(
        State(st): State<Self>,
        rid: Rid,
        headers: HeaderMap,
        body: Bytes,
    ) -> Response {
        finish(
            &rid,
            Self::bootstrap_claim_inner(&st, &headers, &body).await,
        )
    }

    /// The one endpoint authenticated by something other than an API key:
    /// the single-use enrollment token the lead minted on first boot against
    /// an empty database (http-api.md bootstrap; ADR-0023 bootstrap ceremony).
    async fn bootstrap_claim_inner(
        st: &Self,
        headers: &HeaderMap,
        body: &Bytes,
    ) -> Result<Response, ApiError> {
        st.require_writes_open()?;
        let req: BootstrapClaimBody = parse_json(headers, body)?;
        // The token first (`auth.invalid`), the names after, so only the
        // holder of the valid token learns anything about a name (ADR-0026
        // d5; http-api.md bootstrap). The names are checked while the lock
        // still holds the token: a refused name consumes no token and
        // journals nothing, and no concurrent claim sees it consumed.
        let (taken, admin_key_name, tenant_name, person) = {
            let mut guard = st
                .enrollment
                .lock()
                .map_err(|_| ApiError::internal("enrollment token lock poisoned"))?;
            match guard.as_deref() {
                Some(t) if t == req.enrollment_token => {}
                Some(_) => return Err(ApiError::auth_invalid("unknown")),
                None => return Err(ApiError::auth_invalid("consumed")),
            }
            // The claim names the key it mints (ADR-0026 d9).
            let admin_key_name = required_creation_name("/name", req.name.as_deref())?;
            let tenant_name = creation_name(
                "/tenant_name",
                req.tenant_name.as_deref().unwrap_or("default"),
            )?;
            // The person and their sign-in email travel together: the
            // ceremony records the email as accepted, the one way a person
            // the claim names gets a first sign-in (ADR-0045 d2's note, the
            // operator's decision of 2026-11-20).
            // Every admin key belongs to a person, the first one included:
            // a claim names both (ADR-0097 d21).
            let person = match (req.person.as_deref(), req.email.as_deref()) {
                (None, None) => {
                    return Err(ApiError::validation(
                        "/person is required: the person the tenant's first admin key belongs to",
                    )
                    .with_details(json!({ "field": "/person" })));
                }
                (Some(p), Some(e)) => Some(BootstrapPerson {
                    user: creation_name("/person", p)?,
                    email: oml_app::domain::web::Email::parse(e).map_err(|err| {
                        ApiError::validation(format!("/email: {err}"))
                            .with_details(json!({ "field": "/email" }))
                    })?,
                }),
                (Some(_), None) => {
                    return Err(ApiError::validation(
                        "/email is required with /person: the person's sign-in email",
                    )
                    .with_details(json!({ "field": "/email" })));
                }
                (None, Some(_)) => {
                    return Err(ApiError::validation(
                        "/email names the sign-in of the person /person names, and no /person is sent",
                    )
                    .with_details(json!({ "field": "/person" })));
                }
            };
            (guard.take(), admin_key_name, tenant_name, person)
        };
        let boot = BootstrapRequest {
            tenant_name,
            admin_key_name,
            admin_principal: req
                .admin_principal
                .unwrap_or_else(|| "bootstrap/admin".to_owned()),
        };
        match st.app.bootstrap_tenant_for(&boot, person.as_ref()).await {
            Err(e) => {
                // The ceremony commits as one chain, so a failed one
                // journalled nothing and left no tenant; the token stays
                // claimable.
                if let Ok(mut guard) = st.enrollment.lock() {
                    *guard = taken;
                }
                Err(map_app_error(e, ErrorContext::Write))
            }
            Ok(result) => {
                // The PoC ceremony mints the tenant's first ADMIN key
                // directly (the spec's operator tier is out of slice).
                let mut body = key_issued_json(&result.admin_key, Some("root admin key"));
                if let Some(obj) = body.as_object_mut() {
                    obj.insert("tenant_id".to_owned(), json!(result.tenant_id));
                    obj.insert(
                        "root_workspace_id".to_owned(),
                        json!(result.root_workspace_id),
                    );
                }
                Ok(json_response(StatusCode::CREATED, &body))
            }
        }
    }

    async fn get_key(
        State(st): State<Self>,
        rid: Rid,
        Path(key_id): Path<String>,
        headers: HeaderMap,
    ) -> Response {
        finish(&rid, Self::get_key_inner(&st, &key_id, &headers).await)
    }

    /// `GET /v2/keys/{key}`: one key, by id or name, admin by key role,
    /// a revoked key's included; never its value (http-api.md keys, grants,
    /// denials; ADR-0026 d4, d9, d10).
    ///
    /// The caller resolves as `/limits` and `/denials` resolve it, so a
    /// person's `<user>-admin` session reads one key; any other session
    /// capacity is `session_capacity` (ADR-0096 d4).
    async fn get_key_inner(
        st: &Self,
        key_id: &str,
        headers: &HeaderMap,
    ) -> Result<Response, ApiError> {
        let acting = acting(headers, None)?;
        if let Some(caller) = session::session_caller() {
            console::require_admin_session(&caller, "get_key")?;
        }
        let key = reference("key", key_id)?;
        let detail = st
            .app
            .key(acting.bearer(), key)
            .await
            .map_err(|e| map_app_error(e, ErrorContext::Write))?;
        // A connector key's open and revoked connections; a bearer key has
        // none (ADR-0031 d11).
        let connections = st
            .app
            .list_connections(acting.bearer(), Reference::Id(detail.key.key_id))
            .await
            .map_err(|e| map_app_error(e, ErrorContext::Write))?;
        // The key's live connect code, named but never shown (ADR-0067 d3).
        let live_code = st
            .app
            .live_connect_code(acting.bearer(), Reference::Id(detail.key.key_id))
            .await
            .map_err(|e| map_app_error(e, ErrorContext::Write))?;
        let mut view = key_json(&detail, &connections, st.app.key_expired(&detail.key));
        view["live_connect_code"] = live_code.map_or(Value::Null, |c| {
            json!({
                "code_id": c.code_id.to_string(),
                "expires_at": c.expires_at.as_str(),
                "extended": c.extended,
            })
        });
        Ok(json_response(StatusCode::OK, &view))
    }

    async fn mint_connect_code(
        State(st): State<Self>,
        rid: Rid,
        Path(key_id): Path<String>,
        headers: HeaderMap,
        body: Bytes,
    ) -> Response {
        finish(
            &rid,
            Self::mint_connect_code_inner(&st, &key_id, &headers, &body).await,
        )
    }

    /// `POST /v2/keys/{key}/connect-codes`: a fresh connect code for a
    /// connector key, by id or name, shown once; its commit voids the key's
    /// earlier codes (http-api.md keys; ADR-0031 d7, d8). An optional body
    /// `{"ttl_seconds": n}` asks for a lifetime past the ten-minute default,
    /// for a key confined to one workspace (ADR-0067 d3).
    async fn mint_connect_code_inner(
        st: &Self,
        key_id: &str,
        headers: &HeaderMap,
        body: &Bytes,
    ) -> Result<Response, ApiError> {
        st.require_writes_open()?;
        bearer(headers)?;
        let idem = idempotency_key(headers)?;
        let key = reference("key", key_id)?;
        let req: ConnectCodeBody = if body.is_empty() {
            ConnectCodeBody::default()
        } else {
            parse_json(headers, body)?
        };
        // A person's web session key mints a code for one of their own
        // connector keys (ADR-0070 d5; ADR-0045 d9).
        if let Some(caller) = session::session_caller() {
            return Self::connect_code_as_session(
                st,
                caller,
                &key,
                req.ttl_seconds,
                &idem,
                key_id,
                body,
            )
            .await;
        }
        // A resubmission replays the answer without the code, which is
        // shown once, and mints none: a second code would void the first
        // (ADR-0031 d7; #233).
        // The act runs as the caller this request just resolved, so the
        // request costs one of its key's rate, not two (#253, #281).
        let caller = st.console_caller(headers).await?;
        let digest = console::act_digest(key_id, body);
        let claim = match st
            .claim(&caller, "keys.connect_code", &idem, &digest)
            .await?
        {
            console::Claimed::Replayed(replayed) => return Ok(replayed),
            console::Claimed::Act(claim) => claim,
        };
        let ttl_seconds = req.ttl_seconds;
        let reason = req.reason.clone();
        let st = st.clone();
        claim
            .run(async move {
                let code = retry_chain(|| {
                    st.app.mint_connect_code_with_reason(
                        Bearer::Session(&caller),
                        key.clone(),
                        ttl_seconds,
                        reason.as_deref(),
                    )
                })
                .await
                .map_err(|e| console::ActFailure::first(map_app_error(e, ErrorContext::Write)))?;
                let answer = connect_code_json(&code);
                let kept = console::without_secrets(&answer);
                Ok(console::Acted {
                    status: StatusCode::CREATED,
                    answer,
                    kept,
                })
            })
            .await
    }

    async fn revoke_connection(
        State(st): State<Self>,
        rid: Rid,
        Path((key_id, connection_id)): Path<(String, String)>,
        headers: HeaderMap,
        body: Bytes,
    ) -> Response {
        finish(
            &rid,
            Self::revoke_connection_inner(&st, &key_id, &connection_id, &headers, &body).await,
        )
    }

    /// `POST /v2/keys/{key}/connections/{connection_id}/revoke`: one
    /// journalled `connection.revoked`, the key by id or name and the
    /// connection by its id; served whether or not `oauth.issuer` is set,
    /// and an `authorized` connection, like an unknown id, is
    /// `access.not_found` (http-api.md keys; ADR-0031 d1, d11, d12).
    async fn revoke_connection_inner(
        st: &Self,
        key_id: &str,
        connection_id: &str,
        headers: &HeaderMap,
        body: &Bytes,
    ) -> Result<Response, ApiError> {
        st.require_writes_open()?;
        let token = bearer(headers)?;
        let _idem = idempotency_key(headers)?;
        let key = reference("key", key_id)?;
        // A connection has no name; anything but its id names none.
        let connection_id = Uuid::parse_str(connection_id).map_err(|_| ApiError::not_found())?;
        let req: ConnectionRevokeBody = if body.is_empty() {
            ConnectionRevokeBody::default()
        } else {
            parse_json(headers, body)?
        };
        let revoked = retry_chain(|| {
            st.app
                .revoke_connection(&token, key.clone(), connection_id, req.reason.as_deref())
        })
        .await
        .map_err(|e| map_app_error(e, ErrorContext::Write))?;
        Ok(json_response(StatusCode::OK, &connection_json(&revoked)))
    }

    async fn whoami(
        State(st): State<Self>,
        rid: Rid,
        headers: HeaderMap,
        uri: axum::http::Uri,
    ) -> Response {
        let pairs = uri
            .query()
            .and_then(|q| crate::oauth::form_pairs(q.as_bytes()).ok())
            .unwrap_or_default();
        let result = match whoami_person_ask(&pairs) {
            Ok(ask) => Self::whoami_inner(&st, &headers, ask).await,
            Err(e) => Err(e),
        };
        finish(&rid, result)
    }

    /// `GET /v2/whoami`: the calling key's own record, for any live key;
    /// never its denials, and no read is journalled (http-api.md whoami;
    /// ADR-0039 d15). The credential is resolved once, and the person
    /// block read only as asked: absent with `person=false` (#286).
    async fn whoami_inner(
        st: &Self,
        headers: &HeaderMap,
        ask: PersonAsk,
    ) -> Result<Response, ApiError> {
        let acting = acting(headers, None)?;
        let (whoami, person) = st
            .app
            .whoami_served(acting.bearer(), ask)
            .await
            .map_err(|e| map_app_error(e, ErrorContext::Write))?;
        let mut body = whoami_json(&whoami);
        if ask != PersonAsk::Omit
            && let Some(obj) = body.as_object_mut()
        {
            let person = person.as_ref().map_or(Value::Null, person_json);
            obj.insert("person".to_owned(), person);
        }
        if let Some(obj) = body.as_object_mut() {
            // Whether the server's admins are not the caller's, which
            // `oml sync` asks consent on (ADR-0076 d9).
            obj.insert("shared".to_owned(), Value::Bool(st.app.shared()));
        }
        Ok(json_response(StatusCode::OK, &body))
    }

    async fn create_crew(
        State(st): State<Self>,
        rid: Rid,
        headers: HeaderMap,
        body: Bytes,
    ) -> Response {
        finish(&rid, Self::create_crew_inner(&st, &headers, &body).await)
    }

    /// `POST /v2/crews`: a named crew record, admin by key role, journalled
    /// `crew.created`; a name the tenant's crews already hold is
    /// `name.taken`, checked last, and journals nothing (http-api.md crews;
    /// ADR-0026 d5, d8).
    async fn create_crew_inner(
        st: &Self,
        headers: &HeaderMap,
        body: &Bytes,
    ) -> Result<Response, ApiError> {
        st.require_writes_open()?;
        let token = bearer(headers)?;
        let _idem = idempotency_key(headers)?;
        let req: CrewCreateBody = parse_json(headers, body)?;
        let create = CrewCreateRequest {
            name: required_creation_name("/name", req.name.as_deref())?,
            charter_uri: req.charter_uri,
            external_manager: req.external_manager,
        };
        let crew = retry_chain(|| st.app.create_crew(&token, &create))
            .await
            .map_err(|e| map_app_error(e, ErrorContext::Write))?;
        Ok(json_response(StatusCode::CREATED, &crew_json(&crew)))
    }

    async fn list_crews(
        State(st): State<Self>,
        rid: Rid,
        query: Result<Query<Vec<(String, String)>>, QueryRejection>,
        headers: HeaderMap,
    ) -> Response {
        let result = match query {
            Ok(Query(params)) => Self::list_crews_inner(&st, &params, &headers).await,
            Err(e) => Err(ApiError::validation(format!(
                "the query string is not this operation's shape: {e}"
            ))),
        };
        finish(&rid, result)
    }

    /// `GET /v2/crews`: one page of the tenant's crew records in name
    /// order, admin by key role, under a cursor bound to the key
    /// (http-api.md crews and pagination; ADR-0026 d8). Each query parameter
    /// at most once, and an unknown one refused rather than ignored.
    async fn list_crews_inner(
        st: &Self,
        params: &[(String, String)],
        headers: &HeaderMap,
    ) -> Result<Response, ApiError> {
        let token = bearer(headers)?;
        let (limit, cursor) = page_params(params)?;
        let page = st
            .app
            .crews(&token, cursor, limit)
            .await
            .map_err(|e| map_app_error(e, ErrorContext::Write))?;
        Ok(json_response(
            StatusCode::OK,
            &json!({
                "items": page.items.iter().map(crew_json).collect::<Vec<_>>(),
                "next_cursor": page.next_cursor,
            }),
        ))
    }

    async fn get_crew(
        State(st): State<Self>,
        rid: Rid,
        Path(crew_id): Path<String>,
        headers: HeaderMap,
    ) -> Response {
        finish(&rid, Self::get_crew_inner(&st, &crew_id, &headers).await)
    }

    /// `GET /v2/crews/{crew}`: one crew record, by id or name, admin by
    /// key role; one the tenant does not hold is absent (http-api.md crews;
    /// ADR-0026 d4, d8).
    async fn get_crew_inner(
        st: &Self,
        crew_id: &str,
        headers: &HeaderMap,
    ) -> Result<Response, ApiError> {
        let token = bearer(headers)?;
        let crew = reference("crew", crew_id)?;
        let record = st
            .app
            .crew(&token, crew)
            .await
            .map_err(|e| map_app_error(e, ErrorContext::Write))?;
        Ok(json_response(StatusCode::OK, &crew_json(&record)))
    }

    async fn update_crew(
        State(st): State<Self>,
        rid: Rid,
        Path(crew_id): Path<String>,
        headers: HeaderMap,
        body: Bytes,
    ) -> Response {
        finish(
            &rid,
            Self::update_crew_inner(&st, &crew_id, &headers, &body).await,
        )
    }

    /// `POST /v2/crews/{crew}/update`: the record's charter URI or
    /// external manager, at least one, journalled `crew.updated`. The body
    /// is closed, so a `name` is refused, never dropped: a crew's name
    /// never changes (http-api.md crews; ADR-0026 d1, d8).
    async fn update_crew_inner(
        st: &Self,
        crew_id: &str,
        headers: &HeaderMap,
        body: &Bytes,
    ) -> Result<Response, ApiError> {
        st.require_writes_open()?;
        let token = bearer(headers)?;
        let _idem = idempotency_key(headers)?;
        let crew = reference("crew", crew_id)?;
        let req: CrewUpdateBody = parse_json(headers, body)?;
        let update = CrewUpdate {
            charter_uri: req.charter_uri,
            external_manager: req.external_manager,
        };
        let updated = retry_chain(|| st.app.update_crew(&token, crew.clone(), &update))
            .await
            .map_err(|e| map_app_error(e, ErrorContext::Write))?;
        Ok(json_response(StatusCode::OK, &crew_json(&updated)))
    }

    async fn set_workspace_mode(
        State(st): State<Self>,
        rid: Rid,
        Path(workspace_id): Path<String>,
        headers: HeaderMap,
        body: Bytes,
    ) -> Response {
        finish(
            &rid,
            Self::set_workspace_mode_inner(&st, &workspace_id, &headers, &body).await,
        )
    }

    /// `POST /v2/workspaces/{workspace}/mode`: a person's reviewer key sets the
    /// workspace's mode, `in_progress` or `standard`; `standard` on an
    /// in-progress root is its commit, refused while anything in its subtree
    /// is held; journalled `workspace.mode_set` (ADR-0030 d1, d6, d13). The
    /// answer is the node as the key's read serves it.
    async fn set_workspace_mode_inner(
        st: &Self,
        workspace_id: &str,
        headers: &HeaderMap,
        body: &Bytes,
    ) -> Result<Response, ApiError> {
        st.require_writes_open()?;
        acting(headers, None)?;
        let idem = idempotency_key(headers)?;
        let workspace = reference("workspace", workspace_id)?;
        let req: WorkspaceModeBody = parse_json(headers, body)?;
        let mode = WorkspaceMode::parse(&req.mode).ok_or_else(|| {
            ApiError::validation(format!(
                "mode must be in_progress or standard, not {:?}",
                req.mode
            ))
            .with_details(json!({ "field": "/mode" }))
        })?;
        // The act runs as the caller this request just resolved, so the
        // request costs one of its key's rate, not two (#253).
        let caller = Arc::new(st.console_caller(headers).await?);
        let acting: Acting<'static> = Acting::Session(caller.clone());
        let digest = console::act_digest(workspace_id, body);
        let claim = match st.claim(&caller, "workspace.mode", &idem, &digest).await? {
            console::Claimed::Replayed(replayed) => return Ok(replayed),
            console::Claimed::Act(claim) => claim,
        };
        let st = st.clone();
        claim
            .run(async move {
                let updated = retry_chain(|| {
                    st.app
                        .set_workspace_mode(acting.bearer(), workspace.clone(), mode)
                })
                .await
                .map_err(|e| console::ActFailure::first(map_app_error(e, ErrorContext::Write)))?;
                let info = st
                    .app
                    .workspace_info(acting.bearer(), Some(Reference::Id(updated.workspace_id)))
                    .await
                    .map_err(|e| {
                        console::ActFailure::after(map_app_error(e, ErrorContext::Write))
                    })?;
                Ok(console::Acted::new(
                    StatusCode::OK,
                    workspace_view_json(&info),
                ))
            })
            .await
    }

    async fn set_workspace_crew(
        State(st): State<Self>,
        rid: Rid,
        Path(workspace_id): Path<String>,
        headers: HeaderMap,
        body: Bytes,
    ) -> Response {
        finish(
            &rid,
            Self::set_workspace_crew_inner(&st, &workspace_id, &headers, &body).await,
        )
    }

    /// `POST /v2/workspaces/{workspace}/crew`: points the workspace at a
    /// crew record, each by id or name, admin by key role, journalled
    /// `workspace.crew_updated`; a workspace the tenant does not hold is
    /// absent, and so, checked after it, is a crew (http-api.md workspaces;
    /// ADR-0026 d8). The answer is the node as the admin key's structure read
    /// serves it once the update has committed (ADR-0026 d15).
    async fn set_workspace_crew_inner(
        st: &Self,
        workspace_id: &str,
        headers: &HeaderMap,
        body: &Bytes,
    ) -> Result<Response, ApiError> {
        st.require_writes_open()?;
        let token = bearer(headers)?;
        let _idem = idempotency_key(headers)?;
        let workspace = reference("workspace", workspace_id)?;
        let req: WorkspaceCrewBody = parse_json(headers, body)?;
        let crew = reference("/crew", &req.crew)?;
        let updated = retry_chain(|| {
            st.app
                .set_workspace_crew(&token, workspace.clone(), crew.clone())
        })
        .await
        .map_err(|e| map_app_error(e, ErrorContext::Write))?;
        let info = st
            .app
            .workspace_info(&token, Some(Reference::Id(updated.workspace_id)))
            .await
            .map_err(|e| map_app_error(e, ErrorContext::Write))?;
        Ok(json_response(
            StatusCode::OK,
            &workspace_json(
                &info.workspace,
                &info.path,
                info.crew.as_ref(),
                &info.public,
            ),
        ))
    }
}

/// openapi.yaml `RecallTimings`: each stage's milliseconds, in the order
/// the stages ran, and their sum (ADR-0049 d14).
fn timings_json(timings: &oml_app::search::Timings) -> Value {
    let ms = |seconds: f64| (seconds * 1_000_000.0).round() / 1000.0;
    let stages: serde_json::Map<String, Value> = timings
        .stages
        .iter()
        .map(|(stage, seconds)| (stage.as_str().to_owned(), json!(ms(*seconds))))
        .collect();
    let total: f64 = timings.stages.iter().map(|(_, s)| s).sum();
    json!({ "stages_ms": stages, "total_ms": ms(total) })
}

/// `on_similar` as sent: `hold`, the default, or `refuse` (ADR-0050 d1).
fn parse_on_similar(sent: Option<&str>) -> Result<OnSimilar, ApiError> {
    match sent {
        None | Some("hold") => Ok(OnSimilar::Hold),
        Some("refuse") => Ok(OnSimilar::Refuse),
        Some(other) => Err(ApiError::validation(format!(
            "on_similar must be hold or refuse, not {other:?}"
        ))
        .with_details(json!({ "field": "/on_similar" }))),
    }
}

/// openapi.yaml `SimilarItem`: a row the similar check named, as a write's
/// answer and `submission.similar_exists` serve it (ADR-0050 d1).
pub(crate) fn similar_json(similar: &[SimilarItem]) -> Value {
    Value::Array(
        similar
            .iter()
            .map(|s| {
                json!({
                    "artifact_id": s.artifact_id,
                    "claim_key": s.claim_key,
                    "version": s.version,
                    "kind": s.kind,
                    "workspace_id": s.workspace_id,
                    "state": s.state,
                    "relation": s.relation,
                    "jaccard": f64::from(s.jaccard_percent) / 100.0,
                    "own": s.own,
                })
            })
            .collect(),
    )
}

// ---------------------------------------------------------------------------
// Request bodies (field spellings per openapi.yaml)
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
struct SubmitBody {
    #[serde(default)]
    verb: Option<String>,
    #[serde(default)]
    claim_key: Option<String>,
    #[serde(default)]
    kind: Option<String>,
    body: String,
    /// The workspace written in, by id or name; omitted, the key's default
    /// (ADR-0039 d4, d7).
    #[serde(default)]
    workspace: Option<String>,
    #[serde(default)]
    attachments: Vec<String>,
    #[serde(default)]
    derives_from: Vec<Uuid>,
    #[serde(default)]
    simulation_id: Option<String>,
    #[serde(default)]
    #[allow(
        dead_code,
        reason = "declared data, accepted; the PoC journals real time only"
    )]
    simulated_time: Option<String>,
    /// A guardrail's severity (proposed ADR-0037 d2, d10).
    #[serde(default)]
    severity: Option<String>,
    /// A guardrail's optional `oml-gr/1` rule (proposed ADR-0037 d8, d10).
    #[serde(default)]
    rule: Option<Value>,
    /// A skill's `{name, description}` (ADR-0080 d1).
    #[serde(default)]
    skill: Option<Value>,
    /// A document's `{title}` (ADR-0081 d1).
    #[serde(default)]
    document: Option<Value>,
    /// A test case's `{shape}` (ADR-0086 d1).
    #[serde(default)]
    test: Option<Value>,
    /// `hold` (the default) or `refuse` (ADR-0050 d1).
    #[serde(default)]
    on_similar: Option<String>,
    /// When the memory holds, each end a period or an instant (proposed
    /// ADR-0059 d2).
    #[serde(default)]
    valid_from: Option<String>,
    #[serde(default)]
    valid_until: Option<String>,
    /// The origin the author declares (ADR-0057 d1-d3).
    #[serde(default)]
    anchor: Option<Value>,
    /// The media type of `body`, `text/plain` when omitted (ADR-0056 d1).
    #[serde(default)]
    format: Option<String>,
    /// One line, at most 100 characters; required of a non-prose claim
    /// (ADR-0056 d10).
    #[serde(default)]
    title: Option<String>,
    /// `origin: {kind}` (ADR-0063 d1, d2).
    #[serde(default)]
    origin: Option<Value>,
}

/// openapi.yaml `RecallRequest`, closed (ADR-0025 d16).
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RecallBody {
    query: String,
    /// The subtree recalled, by id or name; omitted, the key's default
    /// workspace (ADR-0039 d4).
    workspace: Option<String>,
    k: Option<usize>,
    kinds: Option<Vec<String>>,
    include_text: Option<bool>,
    include_unreviewed: Option<bool>,
    max_tokens: Option<u64>,
    /// Parsed only to be refused while the vocabulary filter is unbuilt
    /// (ADR-0025 d16).
    terms: Option<Vec<String>>,
    /// Parsed only to be refused while the vocabulary filter is unbuilt.
    expand_terms: Option<String>,
    /// The search pipeline by name; omitted, the tenant's default or the
    /// deployment's (ADR-0049 d4).
    search: Option<String>,
    /// `any` (the default) or `all` (ADR-0049 d5).
    #[serde(rename = "match")]
    match_mode: Option<String>,
    /// What the key's last recall served that helped, and what did not;
    /// checked before the recall runs (ADR-0054 d6).
    feedback: Option<Value>,
    /// The answer's per-stage `timings`, where the deployment serves them
    /// (`search.timings`; ADR-0049 d14).
    timings: Option<bool>,
    /// Serve versions whose valid time has ended (proposed ADR-0059 d3).
    include_expired: Option<bool>,
    /// The recall's now: a period or an instant (proposed ADR-0059 d5).
    now: Option<String>,
    /// The origin filters (ADR-0057 d4; ADR-0063 d3).
    anchor_repo: Option<String>,
    anchor_path_prefix: Option<String>,
    origin_kinds: Option<Vec<String>>,
    /// Where to search: `scope`, `wide` or a list of workspaces (ADR-0072
    /// d5); parsed by [`parse_sources`].
    sources: Option<Value>,
    /// The transaction-time instant to read at (ADR-0059 d14).
    as_of: Option<String>,
}

/// `sources` on recall (ADR-0072 d5): a string is a mode, `scope` or
/// `wide`, and an array a fixed set of workspace names or ids; any other
/// shape, and a non-string element, is `request.validation` at `/sources`.
fn parse_sources(value: Option<&Value>) -> Result<Option<oml_app::federation::Sources>, ApiError> {
    use oml_app::federation::Sources;
    let refused = |message: &str| {
        ApiError::validation(message.to_owned()).with_details(json!({ "field": "/sources" }))
    };
    match value {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(mode)) => match mode.as_str() {
            "scope" => Ok(Some(Sources::Scope)),
            "wide" => Ok(Some(Sources::Wide)),
            other => Err(refused(&format!(
                "sources is scope, wide or a list of workspaces, not {other:?}"
            ))),
        },
        Some(Value::Array(items)) => items
            .iter()
            .map(|item| {
                item.as_str().map(str::to_owned).ok_or_else(|| {
                    refused("every element of a sources list is a workspace name or id")
                })
            })
            .collect::<Result<Vec<_>, _>>()
            .map(|names| Some(Sources::List(names))),
        Some(_) => Err(refused("sources is scope, wide or a list of workspaces")),
    }
}

/// `search.sources` (ADR-0072 d8): the mode, the candidates considered, the
/// sources searched with why, and the tail cut.
fn sources_json(report: &oml_app::federation::SourcesReport) -> Value {
    json!({
        "mode": report.mode,
        "considered": report.considered,
        "searched": report.searched.iter().map(|s| json!({
            "workspace_id": s.workspace_id,
            "workspace_path": s.workspace_path,
            "via": s.via.as_str(),
            "estimate": s.estimate,
            "matched": { "words": s.matched_words },
        })).collect::<Vec<_>>(),
        "cut": {
            "count": report.cut.count,
            "matches_at_least": report.cut.matches_at_least,
        },
        // Each workspace left out of the read and why (ADR-0085 O3;
        // decision 2 of 2026-11-29).
        "skipped": report.skipped.iter().map(|s| json!({
            "workspace_id": s.workspace_id,
            "workspace_path": s.workspace_path,
            "reason": s.reason,
        })).collect::<Vec<_>>(),
    })
}

/// openapi.yaml `SourceCheckRequest`, closed (ADR-0057 d5).
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SourceCheckBody {
    rev: String,
    result: String,
    hash: Option<String>,
    path: Option<String>,
    fragment: Option<String>,
}

/// openapi.yaml `WithdrawRequest`, closed (ADR-0083 d13).
#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct WithdrawBody {
    reason: Option<String>,
}

/// openapi.yaml `SupersedeRequest`, closed: it declares every submission
/// field a successor can need beside its own (ADR-0025 d16).
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SupersedeBody {
    body: String,
    /// The claim's latest live version as last read; required (ADR-0057
    /// d19), parsed as optional so its absence names the field.
    #[serde(default)]
    expected_version: Option<Value>,
    /// The successor's own anchor (ADR-0057 d2).
    #[serde(default)]
    anchor: Option<Value>,
    /// The successor's own `origin` (ADR-0063 d2).
    #[serde(default)]
    origin: Option<Value>,
    /// When sent, the target's workspace, by id or name (ADR-0039 d7).
    workspace: Option<String>,
    #[serde(default)]
    retirement: bool,
    kind: Option<String>,
    #[serde(default)]
    attachments: Vec<String>,
    #[serde(default)]
    derives_from: Vec<Uuid>,
    reason: Option<String>,
    #[serde(default)]
    simulation_id: Option<String>,
    #[serde(default)]
    #[allow(
        dead_code,
        reason = "declared data, accepted; the PoC journals real time only"
    )]
    simulated_time: Option<String>,
    #[serde(default)]
    mapping: Option<Value>,
    #[serde(default)]
    terms: Option<Value>,
    #[serde(default)]
    term_status: Option<Value>,
    #[serde(default)]
    successors: Option<Value>,
    /// A guardrail successor's severity (proposed ADR-0037 d10).
    #[serde(default)]
    severity: Option<String>,
    /// A guardrail successor's optional rule (proposed ADR-0037 d10).
    #[serde(default)]
    rule: Option<Value>,
    /// A skill successor's `{name, description}` (ADR-0080 d2).
    #[serde(default)]
    skill: Option<Value>,
    /// A document successor's `{title}` (ADR-0081 d1).
    #[serde(default)]
    document: Option<Value>,
    /// A test successor's `{shape}` (ADR-0086 d1).
    #[serde(default)]
    test: Option<Value>,
    /// `hold` (the default) or `refuse` (ADR-0050 d1).
    #[serde(default)]
    on_similar: Option<String>,
    /// The successor's own valid time; it inherits none (proposed
    /// ADR-0059 d2).
    #[serde(default)]
    valid_from: Option<String>,
    #[serde(default)]
    valid_until: Option<String>,
    /// The successor's own format and title; nothing is inherited, so a
    /// format changes by supersession alone (ADR-0056 d2).
    #[serde(default)]
    format: Option<String>,
    #[serde(default)]
    title: Option<String>,
}

#[derive(Deserialize)]
struct ReviewNextBody {
    /// The subtree filter, by id or name; parsed only to be refused while
    /// the filter is unbuilt. Any JSON value is the field's presence.
    #[serde(default)]
    workspace: Option<Value>,
    /// `person` serves the person lane alone, `reviewer` the rows any
    /// reviewer may approve (ADR-0074 d19; ADR-0080 d16).
    #[serde(default)]
    needs: Option<String>,
}

/// The `needs` of a review read, `person` or `reviewer`, refused naming
/// `field` otherwise (ADR-0074 d19; ADR-0080 d16).
fn parse_needs(needs: Option<&str>, field: &str) -> Result<Option<ReviewLane>, ApiError> {
    needs
        .map(|word| {
            ReviewLane::parse(word).ok_or_else(|| {
                ApiError::validation(format!("needs is person or reviewer, not {word:?}"))
                    .with_details(json!({ "field": field }))
            })
        })
        .transpose()
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TransitionBody {
    to: String,
    /// Why, scanned and journalled with the proposal (ADR-0095 d1).
    #[serde(default)]
    reason: Option<String>,
}

/// `POST /v2/edges`'s body; which members a kind takes is checked after
/// the parse, so each refusal names its JSON Pointer.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct EdgeBody {
    kind: String,
    from_artifact_id: Option<String>,
    to_artifact_id: Option<String>,
    to_workspace_id: Option<String>,
    label: Option<String>,
    /// A brief proposal's reason, scanned and journalled (ADR-0095 d1).
    reason: Option<String>,
}

/// `POST /v2/review/verdicts/bulk`'s body (ADR-0055 d3): the ids as
/// strings, each parsed after the body so a refusal names the field.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BulkBody {
    verdict: String,
    artifact_ids: Vec<String>,
    reason: Option<String>,
    /// Required `true` on an approval that names an imported version
    /// (ADR-0084 d4).
    #[serde(default)]
    attests_not_source_author: bool,
}

/// One bulk item's outcome label: `approved`, `rejected` or `skipped`
/// (ADR-0055 d4, d13).
#[must_use]
pub fn bulk_outcome(item: &BulkItem) -> &'static str {
    match &item.result {
        Ok(outcome) if outcome.state == oml_app::domain::MemoryStatus::Promoted => "approved",
        Ok(_) => "rejected",
        Err(_) => "skipped",
    }
}

/// Counts a bulk verdict's items in `oml_review_bulk_items_total`, once
/// each: an item that replays its idempotency record was counted when it
/// was decided (ADR-0055 d13). The route and the admin page both call it.
pub(crate) fn count_bulk(metrics: &traffic::metrics::Metrics, items: &[BulkItem]) {
    for item in items {
        if !item.result.as_ref().is_ok_and(|o| o.replayed) {
            metrics.bulk_item(bulk_outcome(item));
        }
    }
}

/// A bulk verdict's answer: one outcome per id in the order named, a
/// skipped one with the refusal a single verdict naming it would have
/// answered, and the counts (ADR-0055 d4).
#[must_use]
pub fn bulk_json(items: Vec<BulkItem>) -> Value {
    let mut counts = [0_u64; 3];
    let rows: Vec<Value> = items
        .into_iter()
        .map(|item| {
            let outcome = bulk_outcome(&item);
            match outcome {
                "approved" => counts[0] += 1,
                "rejected" => counts[1] += 1,
                _ => counts[2] += 1,
            }
            match item.result {
                Ok(o) => json!({
                    "artifact_id": item.memory_id,
                    "outcome": outcome,
                    "state": o.state.as_str(),
                    "version": o.version,
                    "journal_seq": o.journal_seq,
                    "same_user": o.same_user,
                    "replayed": o.replayed,
                }),
                Err(e) => {
                    let refusal = map_app_error(e, ErrorContext::Review);
                    json!({
                        "artifact_id": item.memory_id,
                        "outcome": outcome,
                        "code": refusal.code,
                        "message": refusal.message,
                        "details": refusal.details,
                    })
                }
            }
        })
        .collect();
    json!({
        "items": rows,
        "summary": {
            "approved": counts[0],
            "rejected": counts[1],
            "skipped": counts[2],
        },
    })
}

/// The held listing's page as `GET /v2/review/held` serves it.
#[must_use]
pub fn held_page_json(page: &HeldPage) -> Value {
    json!({
        "items": page.items.iter().map(|item| {
            let mut value = memory_json(&item.served, true);
            if let Some(obj) = value.as_object_mut() {
                obj.insert("held_since".to_owned(), json!(item.held_since.as_str()));
                obj.insert("same_user".to_owned(), json!(item.same_user));
                // Only a person's verdict counts on an instruction-class
                // version (ADR-0080 d3, d16).
                let needs_person = item.served.needs_person();
                obj.insert("needs_person".to_owned(), json!(needs_person));
                obj.insert(
                    "needs_person_reason".to_owned(),
                    json!(needs_person.then_some("instruction_needs_person")),
                );
            }
            value
        }).collect::<Vec<_>>(),
        "next_cursor": page.next_cursor,
        // With needs=person, the lane's rows per author key (ADR-0074 d19).
        "lane_authors": page.lane_authors.as_ref().map(|authors| {
            authors
                .iter()
                .map(|(author, held)| json!({ "author_key_id": author, "held": held }))
                .collect::<Vec<_>>()
        }),
    })
}

#[derive(Deserialize)]
struct VerdictBody {
    /// Omitted, the reviewer key's one claimed item (ADR-0039 d10).
    serve_id: Option<String>,
    verdict: String,
    reason: Option<String>,
    /// Required `true` on an approval of an imported version (ADR-0084 d4).
    #[serde(default)]
    attests_not_source_author: bool,
}

/// A workspace or crew reference is a string, classified after the body
/// parses so that a refusal names its JSON Pointer (errors.md; ADR-0026 d3).
/// `POST /v2/keys/{key}/rotate`'s body, which may be empty (ADR-0096 d13).
#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct RotateBody {
    #[serde(default)]
    grace_seconds: Option<u32>,
    /// The admin's reason, which a rotation of another admin's key or a
    /// person's key requires outside `sole_admin` (ADR-0097 d26;
    /// amendment of 2026-12-03, answer 32).
    #[serde(default)]
    reason: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DenyBody {
    workspace: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct GrantBody {
    workspace: String,
    role: String,
    #[serde(default)]
    deny: Vec<DenyBody>,
    /// `subtree`, the default, or `node` (ADR-0044 d4).
    #[serde(default)]
    covers: Option<String>,
    /// The grant lets its key create child workspaces where it reaches;
    /// granting it is widening (ADR-0097 d31).
    #[serde(default)]
    create: bool,
}

/// One workspace an issuance creates in its own act: `name` under
/// `parent`, each by id or name (ADR-0097 d30).
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NewWorkspaceBody {
    parent: String,
    name: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct KeyIssueBody {
    role: String,
    /// Required, and optional here only so that an absent name is refused
    /// with `details.field: name`, which serde's missing-field refusal does
    /// not carry (ADR-0026 d9).
    name: Option<String>,
    #[serde(default)]
    grants: Vec<GrantBody>,
    label: Option<String>,
    principal: Option<String>,
    /// The instant the key stops authenticating (ADR-0079 d1).
    #[serde(default)]
    expiry: Option<String>,
    /// The key's own requests per minute (ADR-0079 d4).
    #[serde(default)]
    requests_per_minute: Option<u32>,
    used_by: Option<String>,
    default_workspace: Option<String>,
    /// The key's crew record, by id or name (ADR-0026 d8).
    crew: Option<String>,
    /// The person the key acts for, by the user's name; the first key
    /// naming a user creates its root (ADR-0044 d2).
    #[serde(default)]
    user: Option<String>,
    /// The person an admin key belongs to, by the user's name; required on
    /// an admin key, with `used_by: person`, and refused on every other role
    /// (ADR-0097 d21).
    #[serde(default)]
    person: Option<String>,
    /// A time box: issued at once for at most a day, settled afterwards
    /// by a second admin person (ADR-0097 d13).
    #[serde(default)]
    timebox: bool,
    /// Parsed only to be refused while the first-admin-key path is unbuilt
    /// (ADR-0039 d9).
    tenant: Option<String>,
    /// A connector key: no value, and a connect code in its place
    /// (ADR-0031 d7).
    #[serde(default)]
    connect_code: bool,
    /// The key's guardrail scope; omitted, the issuance default (proposed
    /// ADR-0037 d4).
    #[serde(default)]
    guardrail_scope: Option<String>,
    /// `curator`, or omitted for a key with no profile (ADR-0030 d8).
    #[serde(default)]
    profile: Option<String>,
    /// The admin's reason, scanned and journalled in the issuance's
    /// `admin.act`; required when the issuance waits on a second admin
    /// person (ADR-0097 d26).
    #[serde(default)]
    reason: Option<String>,
    /// The workspaces the issuance creates in the same act, the key's role's
    /// default grants on each (ADR-0097 d30).
    #[serde(default)]
    create_workspaces: Vec<NewWorkspaceBody>,
    /// The key's binding, `{"kind":"tip"}`, `{"kind":"latest"}` or
    /// `{"kind":"pin","pins":{...}}`; absent takes d7's default (ADR-0085).
    #[serde(default)]
    binding: Option<Value>,
}

/// openapi.yaml `KeyBindingRequest`, closed (ADR-0085 d7).
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct KeyBindingBody {
    binding: Value,
    /// The admin's reason, journalled in a narrowing's `admin.act`.
    #[serde(default)]
    reason: Option<String>,
    /// The binding the caller showed; refused `changed_since` when the key
    /// holds another (ADR-0085, note of 2026-12-04).
    #[serde(default)]
    expected: Option<Value>,
}

/// A binding as a request sends it; `one_person` and `reviewer_tip` are the
/// server's marks and never a caller's (decision 4 of 2026-11-29; R1(b) of
/// 2026-12-01).
fn parse_binding(sent: &Value) -> Result<oml_app::domain::binding::Binding, ApiError> {
    let parsed = oml_app::domain::binding::KeyBinding::from_json(sent).map_err(|e| {
        ApiError::validation(e.to_string())
            .with_details(json!({ "field": "binding", "reason": e.reason() }))
    })?;
    Ok(parsed.binding)
}

/// The most workspaces one issuance creates (ADR-0097 d30): the session
/// issuance's grant bound, chosen, not measured.
pub(crate) const NEW_WORKSPACES_MAX: usize = 16;

/// `create_workspaces[]` as the issuance takes it, each refusal naming its
/// JSON Pointer (ADR-0097 d30).
pub(crate) fn new_workspaces(sent: &[NewWorkspaceBody]) -> Result<Vec<NewWorkspace>, ApiError> {
    // One issuance commits its creations in one chain, so it creates a
    // bounded number (ADR-0097 d30; docs/reference/limits.md).
    if sent.len() > NEW_WORKSPACES_MAX {
        return Err(ApiError::validation(format!(
            "an issuance creates at most {NEW_WORKSPACES_MAX} workspaces"
        ))
        .with_details(json!({ "field": "/create_workspaces", "reason": "too_many" })));
    }
    sent.iter()
        .enumerate()
        .map(|(i, w)| {
            Ok(NewWorkspace {
                parent: reference(&format!("/create_workspaces/{i}/parent"), &w.parent)?,
                name: Name::parse(&w.name).map_err(|refusal| {
                    let field = format!("/create_workspaces/{i}/name");
                    ApiError::validation(format!("{field} {:?}: {refusal}", w.name))
                        .with_details(json!({ "field": field }))
                })?,
            })
        })
        .collect()
}

/// The body of `POST /v2/keys/{key}/connect-codes`, closed; absent, the code
/// lives the ten-minute default (ADR-0067 d3).
#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct ConnectCodeBody {
    #[serde(default)]
    ttl_seconds: Option<i64>,
    /// The admin's reason; a mint that waits on a second admin person
    /// requires it (ADR-0097 d6, d26).
    #[serde(default)]
    reason: Option<String>,
}

/// The revoke body of `POST /v2/keys/{key}/connections/{connection_id}/revoke`,
/// closed; absent, no reason is given.
#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct ConnectionRevokeBody {
    reason: Option<String>,
}

/// openapi.yaml `KeyLimitsRequest`, closed: a member sent replaces the
/// value, `null` clears it, and one not sent keeps it (ADR-0079 d5).
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct KeyLimitsBody {
    #[serde(default, deserialize_with = "sent")]
    expiry: Option<Option<String>>,
    #[serde(default, deserialize_with = "sent")]
    requests_per_minute: Option<Option<u32>>,
    /// The admin's reason; a raise waits on a second admin person and
    /// requires it (ADR-0097 d15, d26).
    #[serde(default)]
    reason: Option<String>,
}

/// A member sent as `null` is `Some(None)`; one not sent is `None`.
fn sent<'de, D, T>(deserializer: D) -> Result<Option<Option<T>>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::<T>::deserialize(deserializer).map(Some)
}

/// A key's `expiry` as the instant it names: RFC 3339 with its offset, so
/// a bare date, which names no instant, is refused (ADR-0079 d1).
fn expiry_instant(sent: &str) -> Result<EventTime, ApiError> {
    parse_date_time(sent).ok_or_else(|| {
        ApiError::validation(
            "expiry is an RFC 3339 instant with its offset, such as 2026-12-01T17:00:00Z",
        )
        .with_details(json!({ "field": "/expiry" }))
    })
}

/// openapi.yaml `DenialRequest`, closed, so a v0.3.0 spelling is refused
/// naming its successor rather than dropped (ADR-0039 d7).
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DenialBody {
    workspace: String,
    /// Scanned and journalled in `key.denied` when sent (ADR-0097 d27
    /// item 2).
    #[serde(default)]
    reason: Option<String>,
}

/// openapi.yaml `WorkspaceCreate`, closed, so a v0.3.0 spelling is refused
/// naming its successor rather than dropped (ADR-0039 d7).
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WorkspaceCreateBody {
    /// Omitted, a user key's own root (ADR-0044 d6).
    #[serde(default)]
    parent: Option<String>,
    name: String,
    /// A crew record's id or name (ADR-0026 d8).
    #[serde(default)]
    crew: Option<String>,
    #[serde(default)]
    prefix: Option<String>,
    /// Why, scanned and journalled with `workspace.create` (ADR-0095 d1).
    #[serde(default)]
    reason: Option<String>,
}

/// openapi.yaml `WorkspaceCrewUpdate`, closed.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WorkspaceCrewBody {
    crew: String,
}

/// openapi.yaml `WorkspaceModeSet`, closed (ADR-0030 d1).
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WorkspaceModeBody {
    mode: String,
}

/// openapi.yaml `CrewCreate`, closed (ADR-0026 d8).
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CrewCreateBody {
    /// Required, and optional here only so that an absent name is refused
    /// with `details.field: /name`, as on key issuance.
    name: Option<String>,
    charter_uri: Option<String>,
    external_manager: Option<String>,
}

/// openapi.yaml `CrewUpdate`, closed: the name is not updatable.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CrewUpdateBody {
    charter_uri: Option<String>,
    external_manager: Option<String>,
}

#[derive(Deserialize)]
struct BootstrapClaimBody {
    enrollment_token: String,
    /// The key's name: required, and checked after the token, so optional
    /// here for the same reason as `KeyIssueBody`'s (ADR-0026 d5, d9).
    #[serde(default)]
    name: Option<String>,
    // PoC extensions: the standalone ceremony names its tenant here.
    #[serde(default)]
    tenant_name: Option<String>,
    #[serde(default)]
    admin_principal: Option<String>,
    /// The person the first admin key acts for: its user root is created
    /// and the key linked to it (ADR-0085 d16; ADR-0089, the operator's
    /// decision of 2026-11-19).
    #[serde(default)]
    person: Option<String>,
    /// The sign-in email of the person `person` names, required with it and
    /// recorded as accepted, an admin's entry (ADR-0045 d2's note, the
    /// operator's decision of 2026-11-20).
    #[serde(default)]
    email: Option<String>,
}

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

/// A value that names a workspace, crew, key or tenant, classified at parse
/// as an id or a name, before any check that consults state. One that is
/// neither — a derived path, an uppercase spelling, hex-and-dash text of
/// version 8 — is `request.validation` with `details.field` naming its place
/// as errors.md spells it: the parameter for a path or query parameter, the
/// header's name, an RFC 6901 JSON Pointer for a body member (http-api.md
/// names and ids; ADR-0026 d3). The app resolves a name after the verb
/// ceiling (ADR-0026 d4).
fn reference(field: &str, value: &str) -> Result<Reference, ApiError> {
    Reference::parse(value).map_err(|refusal| {
        ApiError::validation(format!(
            "{field} {value:?} is neither an id nor a name: {refusal}"
        ))
        .with_details(json!({ "field": field }))
    })
}

/// The `limit` and `cursor` of a listing that takes no other query
/// parameter (http-api.md pagination): each at most once, and an unknown
/// one refused rather than ignored, so a mistyped filter never widens a
/// listing.
fn page_params(params: &[(String, String)]) -> Result<(usize, Option<&str>), ApiError> {
    let (mut limit, mut cursor) = (PAGE_LIMIT_DEFAULT, None);
    let mut seen = HashSet::new();
    for (name, value) in params {
        if !seen.insert(name.as_str()) {
            return Err(ApiError::validation(format!(
                "the query parameter {name} is given more than once"
            )));
        }
        match name.as_str() {
            "limit" => limit = page_limit(value)?,
            "cursor" => cursor = Some(value.as_str()),
            other => {
                return Err(ApiError::validation(format!(
                    "unknown query parameter {other:?}"
                )));
            }
        }
    }
    Ok((limit, cursor))
}

/// [`reference`] over an optional value.
fn optional_reference(field: &str, value: Option<&str>) -> Result<Option<Reference>, ApiError> {
    value.map(|value| reference(field, value)).transpose()
}

/// A name a creation sends, under the creation grammar: one it refuses is
/// `request.validation` naming the field by its JSON Pointer, at parse,
/// never coerced into a name it resembles (http-api.md names and ids;
/// errors.md; ADR-0026 d2, d3).
fn creation_name(field: &'static str, value: &str) -> Result<Name, ApiError> {
    Name::parse(value).map_err(|refusal| {
        ApiError::validation(format!("{field} {value:?}: {refusal}"))
            .with_details(json!({ "field": field }))
    })
}

/// A name a creation must send: absent, `request.validation` naming the
/// field; present, [`creation_name`]'s (ADR-0026 d9).
fn required_creation_name(field: &'static str, value: Option<&str>) -> Result<Name, ApiError> {
    let value = value.ok_or_else(|| {
        ApiError::validation(format!(
            "{field} is required: every creation names its row (ADR-0026 d1)"
        ))
        .with_details(json!({ "field": field }))
    })?;
    creation_name(field, value)
}

async fn healthz(rid: Rid) -> Response {
    finish(
        &rid,
        Ok(json_response(StatusCode::OK, &json!({"status": "ok"}))),
    )
}

/// Every route but the probes while the store holds rows that predate
/// names: the replica cannot serve them safely, so it serves nothing
/// (errors.md `system.unavailable`; ADR-0026 d11).
async fn names_unassigned(rid: Rid) -> Response {
    finish(&rid, Err(ApiError::unavailable("names_assigned")))
}

fn new_uuid() -> Uuid {
    let mut bytes = [0_u8; 16];
    getrandom::getrandom(&mut bytes).expect("the OS random source is available");
    uuid::Builder::from_random_bytes(bytes).into_uuid()
}

pub(crate) fn new_request_id() -> String {
    format!("req_{}", new_uuid().simple())
}

/// Every response carries `X-Request-Id`; error bodies already repeat it as
/// `request_id` (http-api.md conventions).
/// The response carries what the handler resolved, its key, target
/// workspace and refusal code, for the request line (ADR-0042 d2).
fn finish(request_id: &str, result: Result<Response, ApiError>) -> Response {
    let (response, code) = match result {
        Ok(response) => (response, None),
        Err(e) => {
            let code = e.code;
            (e.into_response(request_id), Some(code))
        }
    };
    finish_coded(request_id, response, code)
}

/// [`finish`] for a response the handler already built, refused under
/// `error_code` or not: the OAuth endpoints, whose refusals carry the RFC
/// `error` (ADR-0042 d2).
fn finish_coded(request_id: &str, mut response: Response, error_code: Option<&str>) -> Response {
    if let Ok(value) = HeaderValue::from_str(request_id) {
        response.headers_mut().insert("x-request-id", value);
    }
    response
        .extensions_mut()
        .insert(traffic::Resolved::now(error_code));
    response
}

fn json_response(status: StatusCode, body: &Value) -> Response {
    let mut response = Response::new(Body::from(body.to_string()));
    *response.status_mut() = status;
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json; charset=utf-8"),
    );
    response
}

fn bearer(headers: &HeaderMap) -> Result<String, ApiError> {
    let token = bearer_value(headers);
    if token.is_err() {
        // Refused before any lookup: no key resolved (ADR-0042 d14).
        traffic::credential(None, None);
    }
    token
}

fn bearer_value(headers: &HeaderMap) -> Result<String, ApiError> {
    let value = headers
        .get(header::AUTHORIZATION)
        .ok_or_else(ApiError::auth_missing)?;
    let token = value
        .to_str()
        .ok()
        .and_then(|s| s.strip_prefix("Bearer "))
        .ok_or_else(ApiError::auth_missing)?;
    if token.is_empty() {
        return Err(ApiError::auth_missing());
    }
    Ok(token.to_owned())
}

/// Who a handler acts as: the key value in `Authorization` on a ring route,
/// or, where the facade dispatches for a connection, the caller its access
/// token already resolved to at `/mcp`, so a token is never read as a
/// credential on a ring route (ADR-0031 d10, d11).
enum Acting<'a> {
    Value(String),
    Connection(&'a Caller),
    /// A caller this request already resolved: a session key's, from a
    /// capacity credential by the session gate (ADR-0070 d2), or a console
    /// act's, resolved once before it claims its `Idempotency-Key`, so the
    /// act reads the key's grants again but is not charged a second time
    /// against its rate (#253).
    Session(Arc<Caller>),
}

impl Acting<'_> {
    fn bearer(&self) -> Bearer<'_> {
        match self {
            Acting::Value(value) => Bearer::Key(value),
            Acting::Connection(caller) => Bearer::Connection(caller),
            Acting::Session(caller) => Bearer::Session(caller),
        }
    }
}

fn acting<'a>(headers: &HeaderMap, connection: Option<&'a Caller>) -> Result<Acting<'a>, ApiError> {
    match connection {
        Some(caller) => Ok(Acting::Connection(caller)),
        None => match session::session_caller() {
            Some(caller) => Ok(Acting::Session(caller)),
            None => bearer(headers).map(Acting::Value),
        },
    }
}

/// A listing's position, `created_at` and an id, as the opaque cursor a
/// page names (ADR-0096 d6, d7).
pub(crate) fn position_cursor_of(at: &oml_app::domain::EventTime, id: uuid::Uuid) -> String {
    hex::encode(format!("{}|{id}", at.as_str()))
}

/// The position a cursor [`position_cursor_of`] served names, else
/// `request.validation` naming `cursor`.
pub(crate) fn position_cursor(
    value: &str,
) -> Result<(oml_app::domain::EventTime, uuid::Uuid), ApiError> {
    hex::decode(value)
        .ok()
        .and_then(|b| String::from_utf8(b).ok())
        .and_then(|text| {
            let (at, id) = text.split_once('|')?;
            Some((
                oml_app::domain::EventTime::parse(at).ok()?,
                uuid::Uuid::parse_str(id).ok()?,
            ))
        })
        .ok_or_else(|| {
            ApiError::validation("cursor is not a cursor this listing served")
                .with_details(json!({ "field": "cursor" }))
        })
}

fn idempotency_key(headers: &HeaderMap) -> Result<String, ApiError> {
    let value = headers
        .get("idempotency-key")
        .ok_or_else(ApiError::idempotency_key_required)?;
    let key = value
        .to_str()
        .map_err(|_| ApiError::validation("Idempotency-Key must be visible ASCII"))?;
    if key.is_empty() || key.len() > 256 {
        return Err(ApiError::validation(
            "Idempotency-Key must be 1..=256 characters",
        ));
    }
    Ok(key.to_owned())
}

/// ADR-0022 d4's per-request target header, which v0.4.0 removed.
const WORKAREA_HEADER: &str = "x-oml-workarea";

/// v0.3.0's `X-OML-Workarea` is refused, whatever it holds, naming the
/// `workspace` field that replaces it on this route: `/workspace` in a body,
/// `workspace` in a query (ADR-0039 d7, d11).
fn refuse_workarea_header(headers: &HeaderMap, renamed_to: &str) -> Result<(), ApiError> {
    if headers.contains_key(WORKAREA_HEADER) {
        return Err(ApiError::renamed("X-OML-Workarea", renamed_to));
    }
    Ok(())
}

/// A page's `limit`, at most `api.page_limit_max` (openapi.yaml `Limit`).
fn page_limit(value: &str) -> Result<usize, ApiError> {
    value
        .parse()
        .ok()
        .filter(|l| (1..=PAGE_LIMIT_MAX).contains(l))
        .ok_or_else(|| {
            ApiError::validation(format!("limit must be between 1 and {PAGE_LIMIT_MAX}"))
        })
}

fn parse_json<T: serde::de::DeserializeOwned>(
    headers: &HeaderMap,
    body: &Bytes,
) -> Result<T, ApiError> {
    require_json(headers)?;
    refuse_repeated_member(body)?;
    serde_json::from_slice(body).map_err(not_the_shape)
}

/// A JSON body that repeats a member is refused naming it, before any
/// reading of it (ADR-0079, note of 2026-12-03; #354).
fn refuse_repeated_member(body: &[u8]) -> Result<(), ApiError> {
    match json_members::repeated_member(body) {
        Some(pointer) => Err(ApiError::duplicate_member(&pointer)),
        None => Ok(()),
    }
}

/// [`parse_json`] for a body v0.4.0 renamed fields of: `renamed` sees the
/// body as JSON before it is read as `T`, so a v0.3.0 spelling is refused
/// naming its successor ([`ApiError::renamed`]) where the closed `T` would
/// refuse it only as an unknown field (ADR-0039 d7, d11).
fn parse_json_renamed<T: serde::de::DeserializeOwned>(
    headers: &HeaderMap,
    body: &Bytes,
    renamed: impl Fn(&Value) -> Result<(), ApiError>,
) -> Result<T, ApiError> {
    require_json(headers)?;
    refuse_repeated_member(body)?;
    let value: Value = serde_json::from_slice(body).map_err(not_the_shape)?;
    renamed(&value)?;
    serde_json::from_value(value).map_err(not_the_shape)
}

/// The JSON object at `pointer`, when `body` is one: each v0.3.0 member
/// name in `renames` it carries is refused naming its successor, both as
/// JSON Pointers under `pointer` (ADR-0039 d7).
fn refuse_renamed(body: &Value, pointer: &str, renames: &[(&str, &str)]) -> Result<(), ApiError> {
    let Some(object) = body.as_object() else {
        return Ok(());
    };
    match renames.iter().find(|(old, _)| object.contains_key(*old)) {
        Some((old, new)) => Err(ApiError::renamed(
            &format!("{pointer}/{old}"),
            &format!("{pointer}/{new}"),
        )),
        None => Ok(()),
    }
}

/// `POST /v2/keys`'s v0.3.0 spellings, at the top, in each grant and in
/// each grant's deny entries, refused under their real names and naming
/// their v0.8.0 successors (ADR-0039 d7; ADR-0091 implementation notes).
fn key_issue_renamed(body: &Value) -> Result<(), ApiError> {
    refuse_renamed(
        body,
        "",
        &[
            ("default_workarea_id", "default_workspace"),
            ("tenant_id", "tenant"),
        ],
    )?;
    let grants = body.get("grants").and_then(Value::as_array);
    for (i, grant) in grants.into_iter().flatten().enumerate() {
        let at = format!("/grants/{i}");
        refuse_renamed(grant, &at, &[("workarea_node_id", "workspace")])?;
        let deny = grant.get("deny").and_then(Value::as_array);
        for (j, entry) in deny.into_iter().flatten().enumerate() {
            refuse_renamed(
                entry,
                &format!("{at}/deny/{j}"),
                &[("subtree_node_id", "workspace")],
            )?;
        }
    }
    Ok(())
}

/// A body sent under any media type but `application/json` is refused
/// before it is parsed (errors.md `request.unsupported_media`).
fn require_json(headers: &HeaderMap) -> Result<(), ApiError> {
    if let Some(content_type) = headers.get(header::CONTENT_TYPE) {
        let essence = content_type
            .to_str()
            .unwrap_or("")
            .split(';')
            .next()
            .unwrap_or("")
            .trim()
            .to_ascii_lowercase();
        if essence != "application/json" {
            return Err(ApiError::unsupported_media(&essence));
        }
    }
    Ok(())
}

fn not_the_shape(e: serde_json::Error) -> ApiError {
    ApiError::validation(format!(
        "the request body is not this operation's shape: {e}"
    ))
}

/// A grant's `covers`, `subtree` when omitted; any other value is
/// `request.validation` naming `/grants/<i>/covers` (ADR-0044 d4).
/// An issuance body's grants as the use case takes them, every workspace
/// and deny reference an id or a name, each refusal naming its JSON Pointer
/// (errors.md; ADR-0026 d3).
fn grant_requests(grants: &[GrantBody]) -> Result<Vec<GrantRequest>, ApiError> {
    grants
        .iter()
        .enumerate()
        .map(|(i, g)| {
            Ok(GrantRequest {
                node: reference(&format!("/grants/{i}/workspace"), &g.workspace)?,
                role: parse_grant_role(&g.role)?,
                covers: parse_covers(i, g.covers.as_deref())?,
                deny: g
                    .deny
                    .iter()
                    .enumerate()
                    .map(|(j, d)| {
                        reference(&format!("/grants/{i}/deny/{j}/workspace"), &d.workspace)
                    })
                    .collect::<Result<_, _>>()?,
                create: g.create,
            })
        })
        .collect()
}

fn parse_covers(index: usize, covers: Option<&str>) -> Result<Covers, ApiError> {
    match covers {
        None => Ok(Covers::Subtree),
        Some(value) => Covers::parse(value).ok_or_else(|| {
            ApiError::validation(format!(
                "covers is subtree or node, not {value:?} (ADR-0044 d4)"
            ))
            .with_details(json!({ "field": format!("/grants/{index}/covers") }))
        }),
    }
}

fn parse_role(role: &str) -> Result<Role, ApiError> {
    match role {
        "reader" => Ok(Role::Reader),
        "contributor" => Ok(Role::Contributor),
        "submitter" => Ok(Role::Submitter),
        "reviewer" => Ok(Role::Reviewer),
        "admin" => Ok(Role::Admin),
        "operator" => Ok(Role::Operator),
        "maintenance" => Ok(Role::Maintenance),
        other => Err(ApiError::validation(format!(
            "role must be one of reader, contributor, submitter, reviewer, admin, operator, maintenance — not {other:?}"
        ))),
    }
}

/// A grant role is reader, submitter or reviewer, never contributor, admin
/// or operator (openapi.yaml `GrantRequest.role`; ADR-0093 d1); whether the
/// key role admits it is the app's issuance check.
fn parse_grant_role(role: &str) -> Result<Role, ApiError> {
    match role {
        "reader" => Ok(Role::Reader),
        "submitter" => Ok(Role::Submitter),
        "reviewer" => Ok(Role::Reviewer),
        other => Err(ApiError::validation(format!(
            "a grant role is one of reader, submitter, reviewer — not {other:?}"
        ))),
    }
}

/// The spec's `KeyIssued` (openapi.yaml): the key as `key.issued` journalled
/// it, each stored grant with its id and epoch, the key's permission epoch
/// and the value, shown once (ADR-0025 d2).
fn key_issued_json(issued: &IssuedKey, label: Option<&str>) -> Value {
    let grants: Vec<Value> = issued.access.grants.iter().map(grant_json).collect();
    let mut body = json!({
        "key_id": issued.key_id,
        "name": issued.name.as_str(),
        "role": issued.role.as_str(),
        "principal": issued.principal,
        "crew_id": issued.crew_id,
        "user": issued.user.as_ref().map(named_ref_json),
        "default_workspace_id": issued.default_workspace,
        "used_by": issued.used_by.map(UsedBy::as_str),
        "guardrail_scope": issued.guardrail_scope.as_str(),
        "label": label,
        "expiry": issued.expiry.as_ref().map(|at| at.as_str()),
        "requests_per_minute": issued.requests_per_minute,
        "revoked_at": Value::Null,
        "rotated_from": Value::Null,
        "grants": grants,
        "denials": [],
        "epoch": issued.access.permission_epoch(),
    });
    // An admin's issuance is a widening admin act: `pending_confirmation`
    // until a second admin person confirms it, `effective` where it took
    // effect at once (ADR-0097 d5, d10, d23).
    if let Some(act_id) = issued.act_id {
        body["admin_act"] = json!({
            "act_id": act_id,
            "state": if issued.pending_act.is_some() { "pending_confirmation" } else { "effective" },
        });
    }
    match &issued.connect_code {
        // A connector key has no value; its code stands in the value's
        // place, shown once (ADR-0031 d7).
        Some(code) => body["connect_code"] = connect_code_json(code),
        // Show-once: the value appears exactly here, journalled as
        // issued-without-value (D14).
        None => body["value"] = json!(issued.value),
    }
    body
}

/// openapi.yaml `Denial`: the denial `POST /v2/keys/{key}/denials` adds.
fn denial_json(denial: &oml_app::types::DenialRecord) -> Value {
    json!({
        "denial_id": denial.denial.denial_id,
        "workspace_node_id": denial.denial.node,
        "epoch": denial.epoch,
        // Lifting is not built (ADR-0025 d2).
        "lifted": false,
    })
}

/// openapi.yaml `ConnectCode`: the code shown once, its expiry and the URL
/// to enter as the custom connector (ADR-0031 d7, d8).
fn connect_code_json(code: &ConnectCodeIssued) -> Value {
    let mut body = json!({
        "code_id": code.code_id,
        "code": code.code,
        "expires_at": code.expires_at.as_str(),
        "connector_url": code.connector_url,
    });
    // An admin's mint names its act: pending, the code opens and voids
    // nothing and its life runs from the confirmation (ADR-0097 d6; #576).
    if let Some(act) = code.admin_act {
        body["admin_act"] = json!({ "act_id": act.act_id, "state": act.state.as_str() });
    }
    body
}

/// openapi.yaml `Connection`: one of a key's open or revoked connections,
/// never a token or a digest of one (ADR-0031 d10, d11).
fn connection_json(c: &ConnectionRecord) -> Value {
    json!({
        "connection_id": c.connection_id,
        "client_id": c.client_id,
        "client_kind": c.client_kind.as_str(),
        "redirect_uri": c.redirect_uri,
        "resource": c.resource,
        "state": c.state.as_str(),
        "revoked_cause": match c.state {
            ConnectionState::Revoked(cause) => Value::from(cause.as_str()),
            _ => Value::Null,
        },
    })
}

/// openapi.yaml `Grant`: a stored grant with its id and its epoch, the seq
/// of its `grant.issued` (ADR-0025 d2).
fn grant_json(g: &GrantRecord) -> Value {
    json!({
        "grant_id": g.grant.grant_id,
        "workspace_node_id": g.grant.node,
        "role": g.grant.role.as_str(),
        "covers": g.grant.covers.as_str(),
        "create": g.grant.create,
        "deny": g
            .grant
            .deny
            .iter()
            .map(|d| json!({ "subtree_node_id": d }))
            .collect::<Vec<_>>(),
        "epoch": g.epoch,
    })
}

/// openapi.yaml `Key` as the key read serves it: the row, its attestation as
/// `key.issued` journalled it, its stored grants, its denials in force and
/// its permission epoch, and never the value (ADR-0025 d2; ADR-0026 d8, d9).
/// `revoked_at` is the row's, the `at` of the key's `key.revoked`, and null
/// for a live key, so a revoked key, whose name still resolves, reads as
/// history and never as live (ADR-0026 d10). `expiry` is the row's and
/// `expired` whether it has come, so an expired key reads as that and
/// never as live (ADR-0079 d3). Rotation is unbuilt, so `rotated_from` is
/// null. Nothing stores the label, so the read omits `label` rather than
/// serve a value it has not read.
/// `paused`: `relink` while a re-link pauses the key until its successor
/// rotates it, else `null` (ADR-0097, amendment of 2026-12-05, S9).
pub(crate) fn paused_json(key: &KeyRecord) -> Value {
    match &key.suspended {
        Some(s) if s.cause == oml_app::types::SuspensionCause::Relink => json!("relink"),
        _ => Value::Null,
    }
}

fn key_json(detail: &KeyDetail, connections: &[ConnectionRecord], expired: bool) -> Value {
    let key = &detail.key;
    json!({
        "key_id": key.key_id,
        "credential": key.credential.as_str(),
        "connections": connections.iter().map(connection_json).collect::<Vec<_>>(),
        "name": key.name.as_ref().map(Name::as_str),
        "role": key.role.as_str(),
        "principal": key.principal,
        "crew_id": key.crew_id,
        "user": detail.user.as_ref().map(named_ref_json),
        "default_workspace_id": key.default_workspace,
        "used_by": detail.used_by.map(UsedBy::as_str),
        "guardrail_scope": detail.guardrail_scope.as_str(),
        "profile": key.profile.map(KeyProfile::as_str),
        "expiry": key.expiry.as_ref().map(|at| at.as_str()),
        "expired": expired,
        "requests_per_minute": key.requests_per_minute,
        "binding": key.binding.to_json(),
        // Who manages the key and, for a key passed to a successor, the
        // disabled person it came from, and whether it is paused until
        // rotated (ADR-0097, amendment of 2026-12-05, S9).
        "linked_person": detail.linked_person.as_ref().map(Name::as_str),
        "issuer_person": key.issuer_person.as_ref().map(Name::as_str),
        "relinked_from": key.relinked.as_ref().map(|r| r.from.as_str()),
        "paused": paused_json(key),
        "revoked_at": key.revoked_at.as_ref().map(|at| at.as_str()),
        "rotated_from": Value::Null,
        "grants": detail.access.grants.iter().map(grant_json).collect::<Vec<_>>(),
        // The public nodes the key reads through the flag, apart from its
        // grants (ADR-0098 d9).
        "public_reach": detail.public_reach,
        "denials": detail
            .access
            .denials
            .iter()
            .map(|d| json!({
                "denial_id": d.denial.denial_id,
                "workspace_node_id": d.denial.node,
                "epoch": d.epoch,
                // Only the denials in force are listed (ADR-0025 d2).
                "lifted": false,
            }))
            .collect::<Vec<_>>(),
        "epoch": detail.access.permission_epoch(),
    })
}

/// What `whoami`'s query asks of the person block: `person=false` omits
/// it (#286), `start=true` adds the onboarding status (ADR-0070 d5), and
/// the two together ask for a block and none, so they are refused, as is a
/// `person` that is not a boolean. Other parameters are ignored, as they
/// were before `person`.
fn whoami_person_ask(pairs: &[(String, String)]) -> Result<PersonAsk, ApiError> {
    let start = pairs.iter().any(|(n, v)| n == "start" && v == "true");
    let omit = match pairs.iter().find(|(n, _)| n == "person") {
        None => false,
        Some((_, v)) if v == "true" => false,
        Some((_, v)) if v == "false" => true,
        Some(_) => {
            return Err(ApiError::validation("person must be true or false")
                .with_details(json!({ "field": "person" })));
        }
    };
    match (omit, start) {
        (true, true) => Err(ApiError::validation(
            "start=true reads the person block, so it does not go with person=false",
        )
        .with_details(json!({ "field": "person" }))),
        (true, false) => Ok(PersonAsk::Omit),
        (false, true) => Ok(PersonAsk::WithStart),
        (false, false) => Ok(PersonAsk::Person),
    }
}

/// openapi.yaml `Whoami`: the calling key's own record, each reference
/// `{id, name}` and the default workspace with its `path`, its stored grants
/// without their deny masks, and never its denials (ADR-0039 d15); the
/// record of a person's `<user>-web` session key alone carries `denied`,
/// whether it holds any (#343).
fn whoami_json(whoami: &Whoami) -> Value {
    let key = &whoami.key;
    let named = |r: &oml_app::types::NamedRef| json!({ "id": r.id, "name": r.name.as_str() });
    let mut out = json!({
        "key_id": key.key_id,
        "name": key.name.as_ref().map(Name::as_str),
        "role": key.role.as_str(),
        "principal": key.principal,
        "used_by": key.used_by.as_str(),
        "tenant": whoami.tenant.as_ref().map(named),
        "default_workspace": whoami.default_workspace.as_ref().map(|w| json!({
            "id": w.id,
            "name": w.name.as_str(),
            "path": w.path,
        })),
        "crew": whoami.crew.as_ref().map(named),
        "user": whoami.user.as_ref().map(named),
        "grants": whoami.grants.iter().map(whoami_grant_json).collect::<Vec<_>>(),
        // The scope the key's issuance set (proposed ADR-0037 d5, as
        // ADR-0039 d15 reserved).
        "guardrail_scope": key.guardrail_scope.as_str(),
        // The key's profile, null for none (ADR-0030 d8).
        "profile": key.profile.map(KeyProfile::as_str),
        // When the key stops authenticating and the rate it is held to,
        // each null for none (ADR-0079 d3, d4).
        "expiry": key.expiry.as_ref().map(|at| at.as_str()),
        "requests_per_minute": key.requests_per_minute,
        // A contributor without recall, decided on the server, since the
        // grants above carry no ancestry (ADR-0093 d3).
        "without_recall": whoami.without_recall,
    });
    // A person's `<user>-web` alone is told whether it carries a denial, so
    // the web console draws no form for the key acts that key is refused for
    // good (ADR-0070 d2, d5; #343). No other key's record has the member.
    if let (Some(denied), Some(obj)) = (whoami.denied, out.as_object_mut()) {
        obj.insert("denied".to_owned(), Value::Bool(denied));
    }
    // While a rotated key's previous value still works, when it stops
    // (ADR-0096 d13); absent otherwise.
    if let (Some(until), Some(obj)) = (&whoami.rotation_grace_until, out.as_object_mut()) {
        obj.insert("rotation_grace_until".to_owned(), json!(until.as_str()));
    }
    out
}

/// `whoami`'s `person`: the user a key names, whether it is under the
/// sign-up quotas, its usage and limits there, and its pending deletion
/// request (ADR-0070 d5; ADR-0068 d5, d6, d10).
fn person_json(person: &oml_app::app::Person) -> Value {
    let (usage, quotas) = match &person.limits {
        Some((usage, quotas)) => (
            web::emails::counts_json(usage),
            web::emails::limits_json(quotas),
        ),
        None => (Value::Null, Value::Null),
    };
    let mut out = json!({
        "user": person.user.as_str(),
        "under_quotas": person.limits.is_some(),
        "usage": usage,
        "quotas": quotas,
        // The quota profile's name and the UTC month (ADR-0096 d9).
        "profile": person.profile,
        "period": person.period,
        "deletion_requested_at": person.deletion_requested_at.as_ref().map(|t| t.as_str()),
        "linked_keys": person
            .linked_keys
            .iter()
            .map(|k| json!({ "id": k.id, "name": k.name.as_str() }))
            .collect::<Vec<_>>(),
        "pending_links": person
            .pending_links
            .iter()
            .map(|k| json!({ "id": k.id, "name": k.name.as_str() }))
            .collect::<Vec<_>>(),
        "pending_emails": person
            .pending_emails
            .iter()
            .map(|e| {
                json!({
                    "email": e.email.as_str(),
                    "admin": e.admin,
                    "added_by": {
                        "id": e.added_by,
                        "name": e.added_by_name.as_ref().map(Name::as_str),
                    },
                })
            })
            .collect::<Vec<_>>(),
    });
    // The onboarding status, only when asked (`start=true`): every page's
    // session check calls whoami (ADR-0070 d5, d8).
    if let (Some(status), Some(obj)) = (&person.start, out.as_object_mut()) {
        obj.insert(
            "start".to_owned(),
            json!({
                "connected": status.connected,
                "first_memory": match status.first_memory {
                    Some(oml_app::domain::MemoryStatus::Held) => Some("held"),
                    Some(oml_app::domain::MemoryStatus::Promoted) => Some("promoted"),
                    _ => None,
                },
            }),
        );
    }
    out
}

/// openapi.yaml `WhoamiGrant`: a stored grant as `whoami` serves it, its
/// id, node, role and epoch and never its per-grant deny masks, which name
/// subtrees the key may not read through it, the reason `whoami` omits the
/// key's denials (ADR-0039 d15).
fn whoami_grant_json(g: &GrantRecord) -> Value {
    json!({
        "grant_id": g.grant.grant_id,
        "workspace_node_id": g.grant.node,
        "role": g.grant.role.as_str(),
        "covers": g.grant.covers.as_str(),
        "epoch": g.epoch,
    })
}

/// A reference `{id, name}`, as `user` is served (ADR-0044 d11).
fn named_ref_json(r: &oml_app::types::NamedRef) -> Value {
    json!({ "id": r.id, "name": r.name.as_str() })
}

/// `as_of`, an RFC 3339 `date-time` with an offset and at most six
/// fractional digits, as the fixed-width instant it names; a date, a period
/// or anything else is `request.validation` naming `field` (ADR-0059 d14).
pub(crate) fn parse_as_of(value: Option<&str>, field: &str) -> Result<Option<EventTime>, ApiError> {
    value
        .map(|v| {
            parse_date_time(v).ok_or_else(|| {
                ApiError::validation(
                    "as_of must be an RFC 3339 date-time with an offset and at most microsecond precision",
                )
                .with_details(json!({ "field": field }))
            })
        })
        .transpose()
}

/// Get's query parameters: `as_of` alone, at most once (ADR-0059 d14,
/// d19); any other is refused, never ignored.
fn get_as_of(params: &[(String, String)]) -> Result<Option<EventTime>, ApiError> {
    match params {
        [] => Ok(None),
        [(name, value)] if name == "as_of" => parse_as_of(Some(value), "as_of"),
        [(name, _)] => Err(ApiError::validation(format!(
            "unknown query parameter {name:?}"
        ))),
        _ => Err(ApiError::validation("get takes one query parameter, as_of")),
    }
}

/// The listing's query parameters (openapi.yaml `searchMemories`): each
/// at most once, and an unknown one refused rather than ignored, so a
/// mistyped filter never widens a listing; v0.3.0's `workarea_id` names
/// its successor, `workspace` (ADR-0039 d7).
fn list_request(params: &[(String, String)]) -> Result<ListRequest, ApiError> {
    let mut req = ListRequest {
        own: false,
        workspace: None,
        states: Vec::new(),
        kinds: Vec::new(),
        claim_key: None,
        prefix: None,
        counts: false,
        since: None,
        until: None,
        limit: PAGE_LIMIT_DEFAULT,
        cursor: None,
        anchor: AnchorFilter::default(),
        author: None,
        as_of: None,
        bodies: true,
    };
    let mut anchor_repo = None;
    let mut anchor_path_prefix = None;
    let mut origin_kinds: Option<Vec<String>> = None;
    let mut seen = HashSet::new();
    for (name, value) in params {
        // origin_kinds may be sent comma-separated or repeated, as a
        // generated client explodes a list (ADR-0063 d3).
        if name == "origin_kinds" {
            origin_kinds
                .get_or_insert_with(Vec::new)
                .extend(value.split(',').map(ToOwned::to_owned));
            continue;
        }
        // kinds too, comma-separated or repeated; every kind, each named
        // once in the filter (ADR-0092 d6).
        if name == "kinds" {
            for kind in value.split(',') {
                let kind = MemoryKind::parse(kind).ok_or_else(|| {
                    ApiError::validation(format!("kinds names an unknown kind {kind:?}"))
                        .with_details(json!({ "field": "kinds" }))
                })?;
                if !req.kinds.contains(&kind) {
                    req.kinds.push(kind);
                }
            }
            continue;
        }
        if !seen.insert(name.as_str()) {
            return Err(ApiError::validation(format!(
                "the query parameter {name} is given more than once"
            )));
        }
        let date_time = || {
            parse_date_time(value).ok_or_else(|| {
                ApiError::validation(format!(
                    "{name} must be an RFC 3339 date-time of at most microsecond precision"
                ))
            })
        };
        match name.as_str() {
            "own" => {
                req.own = match value.as_str() {
                    "true" => true,
                    "false" => false,
                    _ => return Err(ApiError::validation("own must be true or false")),
                };
            }
            "workspace" => req.workspace = Some(reference("workspace", value)?),
            // v0.3.0's spelling, refused under its real name (ADR-0039 d7).
            "workarea_id" => return Err(ApiError::renamed("workarea_id", "workspace")),
            "claim_key" => req.claim_key = Some(value.clone()),
            "state" => req.states = vec![StateClause::status(parse_state(value)?)],
            // The single kind became the kinds filter (ADR-0092 d6).
            "kind" => return Err(ApiError::renamed("kind", "kinds")),
            "prefix" => {
                if value.is_empty() {
                    return Err(
                        ApiError::validation("prefix is a non-empty claim key prefix")
                            .with_details(json!({ "field": "prefix" })),
                    );
                }
                // A claim key's start holds no NUL or other control
                // character and is at most CATALOG_PREFIX_MAX bytes, so a
                // read never carries bytes the store refuses (ADR-0092 d6;
                // d12 reading 6).
                if value.chars().any(char::is_control) {
                    return Err(ApiError::validation(
                        "prefix holds a control character: a claim key prefix is printable text",
                    )
                    .with_details(json!({ "field": "prefix" })));
                }
                if value.len() > CATALOG_PREFIX_MAX {
                    return Err(ApiError::validation(format!(
                        "prefix is {} bytes: a claim key prefix is at most {CATALOG_PREFIX_MAX}",
                        value.len()
                    ))
                    .with_details(json!({ "field": "prefix" })));
                }
                req.prefix = Some(value.clone());
            }
            // Whether each entry carries its text; parsed here and read by
            // the handler (ADR-0092 d6).
            "include_text" if value == "true" || value == "false" => {}
            "include_text" => {
                return Err(ApiError::validation("include_text must be true or false")
                    .with_details(json!({ "field": "include_text" })));
            }
            "since" => req.since = Some(date_time()?),
            "until" => req.until = Some(date_time()?),
            "as_of" => req.as_of = parse_as_of(Some(value), "as_of")?,
            "limit" => {
                req.limit = value
                    .parse()
                    .ok()
                    .filter(|l| (1..=PAGE_LIMIT_MAX).contains(l))
                    .ok_or_else(|| {
                        ApiError::validation(format!(
                            "limit must be between 1 and {PAGE_LIMIT_MAX}"
                        ))
                    })?;
            }
            "cursor" => req.cursor = Some(value.clone()),
            "anchor_repo" => anchor_repo = Some(value.as_str()),
            "anchor_path_prefix" => anchor_path_prefix = Some(value.as_str()),
            // `with_own=true` is the merged listing's; false is this one.
            "with_own" if value == "false" => {}
            "with_own" => return Err(ApiError::validation("with_own must be true or false")),
            // `mine=true` is the own listing's (ADR-0083 d3); false is this one.
            "mine" if value == "false" => {}
            other => {
                return Err(ApiError::validation(format!(
                    "unknown query parameter {other:?}"
                )));
            }
        }
    }
    req.anchor = anchor_filter(anchor_repo, anchor_path_prefix, origin_kinds.as_deref(), "")?;
    Ok(req)
}

/// Whether a refusal is one of authority, which preview answers as the
/// HTTP error submit or supersede would: no or a bad key, the request rate,
/// the verb ceiling and every `access.*` grant refusal (ADR-0082 d10).
fn is_authority_refusal(refusal: &ApiError) -> bool {
    refusal.code.starts_with("auth.")
        || refusal.code.starts_with("access.")
        || refusal.code == "limit.rate"
}

/// `MemoryPreview` (openapi.yaml; ADR-0082 d5): what capture would decide,
/// and the refusal in the error object's shape when it would refuse. A
/// refusal before the body was read answers no facts.
fn preview_json(preview: Option<&Preview>, refusal: Option<&ApiError>) -> Value {
    let mut out = json!({
        "would_capture": refusal.is_none(),
        "refusal": refusal.map(ApiError::error_object),
        "findings": preview.map_or_else(Vec::new, |p| p.findings.iter().map(scan_finding_json).collect()),
        "needs_person": preview.is_some_and(|p| p.needs_person),
        "body_bytes": preview.map(|p| p.body_bytes),
        "budget_tokens": preview.map(|p| p.budget_tokens),
    });
    if let (Some(p), Some(obj)) = (preview, out.as_object_mut()) {
        if let Some(rule) = &p.rule {
            obj.insert("rule".to_owned(), rule.clone());
        }
        if let Some(name) = &p.offered_as {
            obj.insert("offered_as".to_owned(), json!(name));
            obj.insert(
                "shadows".to_owned(),
                p.shadows
                    .iter()
                    .map(|sh| {
                        json!({
                            "workspace": sh.workspace_path,
                            "relation": if sh.shadowed_by { "shadowed_by" } else { "shadows" },
                        })
                    })
                    .collect(),
            );
        }
        if let Some(n) = p.set_after {
            obj.insert(
                "set_after".to_owned(),
                json!({ "size": n, "cap": oml_app::domain::guardrail::SET_CAP }),
            );
        }
        // A document's passages, each as recall's hit names its passage
        // (ADR-0081 d3, d4; ADR-0082 d5).
        if let Some(passages) = &p.passages {
            obj.insert(
                "passages".to_owned(),
                passages
                    .iter()
                    .map(|p| {
                        json!({
                            "fragment": p.fragment,
                            "ordinal": p.ordinal,
                            "start_line": p.start_line,
                            "end_line": p.end_line,
                            "heading_path": p.heading_path,
                        })
                    })
                    .collect(),
            );
        }
    }
    out
}

/// A submit's app request from its body, refused by name where the body is
/// not the operation's shape: the one parse submit and preview share
/// (ADR-0082 d5).
fn submit_request(
    headers: &HeaderMap,
    body: &Bytes,
    idem_key: String,
) -> Result<SubmitRequest, ApiError> {
    let req: SubmitBody = parse_json(headers, body)?;
    // kind defaults to memory, and an omitted verb is the app's to
    // choose from derives_from (ADR-0039 d3).
    let kind = parse_kind(req.kind.as_deref().unwrap_or("memory"))?;
    let verb = match req.verb.as_deref() {
        None => None,
        Some("remember") => Some(SubmitVerb::Remember),
        // learn asserts a derived claim: lineage is required, never
        // optional (errors.md submission.lineage_required).
        Some("learn") if req.derives_from.is_empty() => {
            return Err(ApiError::new(
                StatusCode::UNPROCESSABLE_ENTITY,
                "submission.lineage_required",
                "learn asserts a derived claim, so its lineage is required; a derived conclusion without nameable lineage is remember with kind derived_fact.",
                "verb learn with an empty or omitted derives_from",
            ));
        }
        Some("learn") => Some(SubmitVerb::Learn),
        Some(other) => {
            return Err(ApiError::validation(format!(
                "verb must be remember or learn, not {other:?}"
            )));
        }
    };
    // The limit counts the NFC body, the form capture stores
    // (http-api.md limits; ADR-0025 d6).
    let text = nfc(&req.body);
    if text.len() > MAX_BODY_BYTES {
        return Err(ApiError::payload_too_large("the claim body"));
    }
    refuse_attachments(&req.attachments)?;
    refuse_simulation(req.simulation_id.as_ref())?;
    let workspace = optional_reference("/workspace", req.workspace.as_deref())?;

    Ok(SubmitRequest {
        on_similar: parse_on_similar(req.on_similar.as_deref())?,
        idempotency_key: idem_key,
        claim_key: req.claim_key,
        verb,
        kind,
        body: text,
        workspace,
        derives_from: req.derives_from,
        severity: parse_severity(req.severity.as_deref())?,
        rule: req.rule,
        kind_fields: parse_kind_fields(req.skill, req.document, req.test)?,
        valid_from: req.valid_from,
        valid_until: req.valid_until,
        anchor: parse_anchor(req.anchor.as_ref())?,
        format: req.format,
        title: req.title,
        origin: parse_origin(req.origin.as_ref())?,
    })
}

/// A supersession's app request from its body, refused by name where the
/// body is not the operation's shape: the one parse supersede and preview
/// share (ADR-0082 d5).
fn supersede_request(
    headers: &HeaderMap,
    body: &Bytes,
    idem_key: String,
    target_id: Uuid,
    refuse_vocabulary_target: bool,
) -> Result<SupersedeRequest, ApiError> {
    let req: SupersedeBody = parse_json(headers, body)?;
    let text = nfc(&req.body);
    if text.len() > MAX_BODY_BYTES {
        return Err(ApiError::payload_too_large("the claim body"));
    }
    let kind = req.kind.as_deref().map(parse_kind).transpose()?;
    refuse_attachments(&req.attachments)?;
    refuse_simulation(req.simulation_id.as_ref())?;
    // Vocabulary successors are unbuilt: their fields are parsed so the
    // closed body can name them, and refused by name (ADR-0025 d16).
    for (field, sent) in [
        ("mapping", req.mapping.is_some()),
        ("terms", req.terms.is_some()),
        ("term_status", req.term_status.is_some()),
        ("successors", req.successors.is_some()),
    ] {
        if sent {
            return Err(ApiError::validation(format!(
                "{field} on supersede is not built: vocabulary successors are outside this slice, so the field is refused, never dropped"
            )));
        }
    }
    Ok(SupersedeRequest {
        on_similar: parse_on_similar(req.on_similar.as_deref())?,
        idempotency_key: idem_key,
        target_id,
        body: text,
        kind,
        retirement: req.retirement,
        derives_from: req.derives_from,
        reason: req.reason,
        workspace: optional_reference("/workspace", req.workspace.as_deref())?,
        refuse_vocabulary_target,
        severity: parse_severity(req.severity.as_deref())?,
        rule: req.rule,
        kind_fields: parse_kind_fields(req.skill, req.document, req.test)?,
        valid_from: req.valid_from,
        valid_until: req.valid_until,
        anchor: parse_anchor(req.anchor.as_ref())?,
        origin: parse_origin(req.origin.as_ref())?,
        expected_version: parse_expected_version(req.expected_version)?,
        format: req.format,
        title: req.title,
    })
}

/// The origin filters, each checked against its grammar and refused naming
/// it (ADR-0057 d3, d4); `base` is `/` for a body's field and empty for a
/// query parameter.
pub(crate) fn anchor_filter(
    repo: Option<&str>,
    path_prefix: Option<&str>,
    origin_kinds: Option<&[String]>,
    base: &str,
) -> Result<AnchorFilter, ApiError> {
    let origin_kinds = match origin_kinds {
        None => Vec::new(),
        Some(kinds) => {
            origin_grammar::parse_kinds(kinds.iter().map(String::as_str)).map_err(|why| {
                ApiError::validation(format!("origin_kinds: {why}"))
                    .with_details(json!({ "field": format!("{base}origin_kinds") }))
            })?
        }
    };
    if let Some(repo) = repo {
        anchor_grammar::check_repo(repo).map_err(|why| {
            ApiError::validation(format!("anchor_repo: {why}"))
                .with_details(json!({ "field": format!("{base}anchor_repo") }))
        })?;
    }
    if let Some(prefix) = path_prefix {
        anchor_grammar::check_path_prefix(prefix).map_err(|why| {
            ApiError::validation(format!("anchor_path_prefix: {why}"))
                .with_details(json!({ "field": format!("{base}anchor_path_prefix") }))
        })?;
    }
    Ok(AnchorFilter {
        repo: repo.map(ToOwned::to_owned),
        path_prefix: path_prefix.map(ToOwned::to_owned),
        origin_kinds,
    })
}

/// A body's `origin`, a closed object whose `kind` is one of the seven,
/// refused naming the field (ADR-0063 d1).
pub(crate) fn parse_origin(origin: Option<&Value>) -> Result<Option<OriginKind>, ApiError> {
    origin
        .filter(|o| !o.is_null())
        .map(|o| {
            OriginKind::from_json(o, "/origin").map_err(|e| {
                ApiError::validation(format!("origin: {e}"))
                    .with_details(json!({ "field": e.field }))
            })
        })
        .transpose()
}

/// A body's `anchor`, checked against the grammar and refused naming the
/// field, such as `/anchor/path` (ADR-0057 d3).
pub(crate) fn parse_anchor(anchor: Option<&Value>) -> Result<Option<Anchor>, ApiError> {
    anchor
        .filter(|a| !a.is_null())
        .map(|a| {
            Anchor::from_json(a, "/anchor").map_err(|e| {
                ApiError::validation(format!("anchor: {e}"))
                    .with_details(json!({ "field": e.field }))
            })
        })
        .transpose()
}

/// A supersession's `expected_version`: required, an integer of at least 1
/// (ADR-0057 d19).
pub(crate) fn parse_expected_version(sent: Option<Value>) -> Result<u32, ApiError> {
    let refused = |why: &str| {
        ApiError::validation(format!("expected_version: {why}"))
            .with_details(json!({ "field": "/expected_version" }))
    };
    let Some(sent) = sent else {
        return Err(refused("required: the claim's latest version as last read"));
    };
    sent.as_u64()
        .and_then(|v| u32::try_from(v).ok())
        .filter(|v| *v >= 1)
        .ok_or_else(|| refused("an integer of at least 1"))
}

/// A listing's `state` filter (openapi.yaml `searchMemories`).
fn parse_state(state: &str) -> Result<MemoryStatus, ApiError> {
    match state {
        "held" => Ok(MemoryStatus::Held),
        "promoted" => Ok(MemoryStatus::Promoted),
        "demoted" => Ok(MemoryStatus::Demoted),
        "rejected" => Ok(MemoryStatus::Rejected),
        "erased" => Ok(MemoryStatus::Erased),
        "withdrawn" => Ok(MemoryStatus::Withdrawn),
        other => Err(ApiError::validation(format!("unknown state {other:?}"))),
    }
}

/// The submit body's kind, stored as sent (http-api.md submit; ADR-0025
/// d8); an unknown one is refused, never coerced to `memory`. Kind
/// `guardrail` carries its `severity` and `rule` beside it (proposed
/// ADR-0037 d10).
fn parse_kind(kind: &str) -> Result<MemoryKind, ApiError> {
    MemoryKind::parse(kind).ok_or_else(|| ApiError::validation(format!("unknown kind {kind:?}")))
}

/// The one `skill`, `document` or `test` object a body sends, shaped as
/// openapi.yaml says, each refused naming its field: two at once, an
/// unknown member, a member of the wrong type, or an unknown test shape.
/// Whether the kind takes it is the use case's to decide (ADR-0080 d1;
/// ADR-0081 d1; ADR-0086 d1).
fn parse_kind_fields(
    skill: Option<Value>,
    document: Option<Value>,
    test: Option<Value>,
) -> Result<Option<KindFields>, ApiError> {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Skill {
        name: String,
        description: String,
    }
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Document {
        #[serde(default)]
        title: Option<String>,
    }
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Test {
        shape: String,
    }
    let sent: Vec<(&str, Value)> = [("skill", skill), ("document", document), ("test", test)]
        .into_iter()
        .filter_map(|(name, value)| value.map(|v| (name, v)))
        .collect();
    let shape_error = |field: &str, what: &str| {
        ApiError::validation(format!("{field} is {what}"))
            .with_details(json!({ "field": format!("/{field}") }))
    };
    match sent.as_slice() {
        [] => Ok(None),
        [(name, value)] => match *name {
            "skill" => {
                let Skill { name, description } =
                    serde_json::from_value(value.clone()).map_err(|_| {
                        shape_error("skill", "an object {name, description}, both strings")
                    })?;
                Ok(Some(KindFields::Skill { name, description }))
            }
            "document" => {
                let Document { title } = serde_json::from_value(value.clone())
                    .map_err(|_| shape_error("document", "an object {title?}, title a string"))?;
                Ok(Some(KindFields::Document { title }))
            }
            _ => {
                let Test { shape } = serde_json::from_value(value.clone())
                    .map_err(|_| shape_error("test", "an object {shape}"))?;
                let shape = TestShape::parse(&shape).ok_or_else(|| {
                    ApiError::validation(format!(
                        "test.shape is recall, guardrail, skill or document, not {shape:?}"
                    ))
                    .with_details(json!({ "field": "/test/shape" }))
                })?;
                Ok(Some(KindFields::Test { shape }))
            }
        },
        [_, (second, _), ..] => Err(ApiError::validation(
            "a version carries one of skill, document and test, the object of its kind",
        )
        .with_details(json!({ "field": format!("/{second}") }))),
    }
}

/// A guardrail's `severity`, `never`, `must` or `should`; any other word is
/// refused naming the field, never coerced (proposed ADR-0037 d2). Whether
/// the kind admits one is the use case's to decide (d10).
fn parse_severity(severity: Option<&str>) -> Result<Option<Severity>, ApiError> {
    severity
        .map(|word| {
            Severity::parse(word).ok_or_else(|| {
                ApiError::validation(format!(
                    "severity must be never, must or should, not {word:?}"
                ))
                .with_details(json!({ "field": "/severity" }))
            })
        })
        .transpose()
}

/// A key's `guardrail_scope`, `workspace` or `ancestors`; any other word,
/// `off` included, is refused naming the field (proposed ADR-0037 d4).
/// A key's `profile`: `curator` or omitted (ADR-0030 d8).
fn parse_profile(profile: Option<&str>) -> Result<Option<KeyProfile>, ApiError> {
    profile
        .map(|word| {
            KeyProfile::parse(word).ok_or_else(|| {
                ApiError::validation(format!("profile must be curator, not {word:?}"))
                    .with_details(json!({ "field": "/profile" }))
            })
        })
        .transpose()
}

fn parse_guardrail_scope(scope: Option<&str>) -> Result<Option<GuardrailScope>, ApiError> {
    scope
        .map(|word| {
            GuardrailScope::parse(word).ok_or_else(|| {
                ApiError::validation(format!(
                    "guardrail_scope must be workspace or ancestors, not {word:?}: no off value exists, and an admin who wants none issues the key where none applies"
                ))
                .with_details(json!({ "field": "/guardrail_scope" }))
            })
        })
        .transpose()
}

/// The longest catalog `prefix`, in bytes (ADR-0092 d12 reading 6): the
/// server sets no claim key maximum, so this bounds the read alone.
const CATALOG_PREFIX_MAX: usize = 1024;

/// The recall `kinds` filter: absent is no filter, a sent one names any
/// kind but `test`, repeated or not, and an empty or unknown one, or one
/// naming `test`, is refused naming the field: a test case is never a hit
/// (openapi.yaml `RecallRequest.kinds`; ADR-0092 d1; ADR-0086 d1).
fn parse_hit_kinds(kinds: Option<&[String]>) -> Result<Vec<MemoryKind>, ApiError> {
    let Some(kinds) = kinds else {
        return Ok(Vec::new());
    };
    if kinds.is_empty() {
        return Err(
            ApiError::validation("an empty kinds is refused: omit kinds for no filter")
                .with_details(json!({ "field": "/kinds" })),
        );
    }
    let mut parsed: Vec<MemoryKind> = Vec::with_capacity(kinds.len());
    for name in kinds {
        let kind = MemoryKind::parse(name).ok_or_else(|| {
            ApiError::validation(format!("kinds names an unknown kind {name:?}"))
                .with_details(json!({ "field": "/kinds" }))
        })?;
        if kind == MemoryKind::Test {
            return Err(ApiError::validation(
                "kinds names test: a test case is never a recall hit; the catalog lists tests (a read without a query, kinds test)",
            )
            .with_details(json!({ "field": "/kinds" })));
        }
        if !parsed.contains(&kind) {
            parsed.push(kind);
        }
    }
    Ok(parsed)
}

/// No upload sessions exist in the PoC, so every attachment digest fails the
/// completed-session check — fail closed (errors.md submission.attachment_missing).
fn refuse_attachments(attachments: &[String]) -> Result<(), ApiError> {
    if attachments.is_empty() {
        Ok(())
    } else {
        Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "submission.attachment_missing",
            "The claim and its files are one signed unit; the envelope binds only bytes the service already holds and has digest-verified (D3).",
            "no completed upload session owns these digests (attachment uploads are outside the PoC slice)",
        ))
    }
}

/// No simulations exist in the PoC; a named one is absent, and the fence
/// hides rather than advertises (errors.md `simulation` preamble).
fn refuse_simulation(simulation_id: Option<&String>) -> Result<(), ApiError> {
    match simulation_id {
        None => Ok(()),
        Some(_) => Err(ApiError::not_found()),
    }
}

/// The lead write-path shape from the oml-pg phase: a chain-head conflict is
/// a typed refusal, and the writer re-reads the head (each `App` call does)
/// and retries.
pub(crate) async fn retry_chain<T, Fut, F>(mut call: F) -> Result<T, AppError>
where
    F: FnMut() -> Fut,
    Fut: Future<Output = Result<T, AppError>>,
{
    let mut attempt = 0;
    loop {
        match call().await {
            Err(AppError::Store(
                StoreError::SeqConflict { .. } | StoreError::PrevHashConflict { .. },
            )) if attempt + 1 < CHAIN_RETRIES => attempt += 1,
            other => return other,
        }
    }
}

/// The spec's `Memory` object (openapi.yaml components.schemas.Memory) as
/// the calling key is served it (ADR-0025 d3, d12). Fields the slice does
/// not model — provenance, simulation, self-signing, attachments, held-item
/// expiry — are emitted at their fixed PoC values rather than omitted, so
/// clients see the full shape.
#[must_use]
/// A version's latest source check, served only on a promoted version: a
/// held one carries none, so no mark ever derives from it (ADR-0057 d5).
fn source_check(m: &MemoryRecord) -> Option<&SourceCheck> {
    (m.status == MemoryStatus::Promoted)
        .then_some(m.source_check.as_deref())
        .flatten()
}

/// `ScanFinding` (openapi.yaml; ADR-0074 d23): one finding of a version's
/// list, never the matched text.
pub fn scan_finding_json(f: &oml_app::types::VersionFinding) -> Value {
    json!({
        "class": f.class,
        "rule": f.rule,
        "verdict": f.verdict.as_str(),
        "rule_set": f.rule_set,
        "field": f.field,
        "line": f.line,
        "via": f.via,
        "span": f.span.map(|(a, b)| [a, b]),
        "found_by": f.found_by.as_str(),
        "event_seq": f.event_seq,
        "migrated_from": f.migrated_from,
    })
}

/// `SourceChecked` (openapi.yaml; ADR-0057 d5, d18).
pub fn source_checked_json(check: &SourceCheck) -> Value {
    json!({
        "rev": check.rev,
        "at": check.at.as_str(),
        "result": check.result.as_str(),
        "moved_to": check.moved_to.as_ref().map(|(path, fragment)| json!({
            "path": path,
            "fragment": fragment,
        })),
    })
}

/// The longest preview a catalog entry of a kind without a description
/// carries, in characters (ADR-0092 d11 answer 7).
const PREVIEW_CHARS: usize = 160;

/// The catalog's `counts` (ADR-0092 d6): each kind's number, or
/// `{"at_least": cap}` above the cap.
fn counts_json(counts: &[(MemoryKind, oml_app::types::KindCount)]) -> Value {
    Value::Object(
        counts
            .iter()
            .map(|(kind, count)| {
                (
                    kind.as_str().to_owned(),
                    match count {
                        oml_app::types::KindCount::Exact(n) => json!(n),
                        oml_app::types::KindCount::AtLeast(n) => json!({ "at_least": n }),
                    },
                )
            })
            .collect(),
    )
}

/// A catalog entry (ADR-0092 d6): [`memory_json`], with `text` only under
/// `include_text`, and the projection of its kind: `needs_person`, true
/// on a held instruction alone; a skill's `name`, `description`, `uri` and `prompt`
/// (null when the scope does not offer it); a guardrail's `in_force`; a
/// document's `title`, `uri` and `size`; a steering row's `applies_here`;
/// and for a memory or a derived fact a description the server cut, at
/// most 160 characters, marked `preview: true`.
pub fn catalog_item_json(
    served: &ServedMemory,
    include_text: bool,
    mark: Option<&oml_app::types::CatalogMark>,
) -> Value {
    use oml_app::types::CatalogMark;
    let mut value = memory_json(served, include_text);
    let m = &served.memory;
    let Some(obj) = value.as_object_mut() else {
        return value;
    };
    // Only a held instruction still waits for a person's verdict (ADR-0092
    // d6; ADR-0080 d16).
    obj.insert(
        "needs_person".to_owned(),
        json!(m.status == MemoryStatus::Held && served.needs_person()),
    );
    // The workspace's own name, the last segment of its path, which a
    // resource URI carries (ADR-0080 d7; ADR-0081 d6).
    let workspace_name = served
        .workspace_path
        .as_deref()
        .and_then(|p| p.rsplit('.').next())
        .unwrap_or_default();
    match (m.kind, m.kind_fields.as_deref(), mark) {
        (MemoryKind::Skill, Some(KindFields::Skill { name, description }), _) => {
            obj.insert("name".to_owned(), json!(name));
            obj.insert("description".to_owned(), json!(description));
            obj.insert(
                "uri".to_owned(),
                json!(oml_app::domain::skills::skill_uri(workspace_name, name)),
            );
            let prompt = match mark {
                Some(CatalogMark::Skill { prompt }) => prompt.clone(),
                _ => None,
            };
            obj.insert("prompt".to_owned(), json!(prompt));
        }
        (MemoryKind::Guardrail, _, Some(CatalogMark::Guardrail { in_force })) => {
            obj.insert("in_force".to_owned(), json!(in_force));
        }
        (MemoryKind::Steering, _, Some(CatalogMark::Steering { applies_here })) => {
            obj.insert("applies_here".to_owned(), json!(applies_here));
        }
        (MemoryKind::Document, fields, _) => {
            let title = match fields {
                Some(KindFields::Document { title: Some(t) }) => Some(t.clone()),
                _ => m.format.title.clone(),
            };
            obj.insert("title".to_owned(), json!(title));
            let path = m.claim_key.strip_prefix("doc/").unwrap_or(&m.claim_key);
            obj.insert(
                "uri".to_owned(),
                json!(format!("oml://workspace/{workspace_name}/doc/{path}")),
            );
            obj.insert("size".to_owned(), json!(m.body_bytes));
        }
        (MemoryKind::Memory | MemoryKind::DerivedFact, _, _) => {
            let mut preview: String = m.body.chars().take(PREVIEW_CHARS).collect();
            if m.body.chars().count() > PREVIEW_CHARS {
                preview = preview.trim_end().to_owned();
            }
            obj.insert("description".to_owned(), json!(preview));
            obj.insert("preview".to_owned(), json!(true));
        }
        _ => {}
    }
    value
}

/// A recall hit's claim item (ADR-0092 d3): [`memory_json`], and for an
/// instruction what a choice needs and nothing that runs it. A skill hit
/// carries its `name`, `description`, the `prompt` that runs it and the
/// `uri` that reads its body, and as `text` its description, never its
/// body; a guardrail hit its severity, rule and text, and `in_force: true`,
/// since only an applicable one is a hit. A held instruction is marked
/// `needs_person`, as only a person's verdict promotes it (ADR-0080 d16).
pub fn recall_hit_memory_json(hit: &oml_app::types::RecallHit, include_text: bool) -> Value {
    let mut value = memory_json(&hit.served, include_text);
    let m = &hit.served.memory;
    let Some(obj) = value.as_object_mut() else {
        return value;
    };
    if let (Some(skill), Some(KindFields::Skill { name, description })) =
        (&hit.skill, m.kind_fields.as_deref())
    {
        obj.insert("name".to_owned(), json!(name));
        obj.insert("description".to_owned(), json!(description));
        obj.insert("prompt".to_owned(), json!(skill.prompt));
        obj.insert("uri".to_owned(), json!(skill.uri));
        if include_text {
            obj.insert("text".to_owned(), json!(description));
        }
    }
    if m.kind == MemoryKind::Guardrail {
        obj.insert("in_force".to_owned(), json!(true));
    }
    if m.kind.class() == oml_app::domain::ClaimClass::Instruction && m.status == MemoryStatus::Held
    {
        obj.insert("needs_person".to_owned(), json!(true));
    }
    value
}

pub fn memory_json(served: &ServedMemory, include_text: bool) -> Value {
    let m = &served.memory;
    // The approving verdict that ratified a promoted version: when it was
    // given and by what kind of reviewer, never by whom; none on a version
    // that is not promoted, and none wherever principal is null, since
    // ADR-0044 d9's list of what an anonymous row keeps names no approval
    // (ADR-0077 d1, d2, d4).
    let approval = (m.status == MemoryStatus::Promoted && !served.anonymous)
        .then_some(m.approval.as_deref())
        .flatten();
    // A version an admin fix wrote names no author to a reader: no reader
    // learns which admin (ADR-0089 d7).
    let fix_written = m.approval.as_deref().is_some_and(|a| a.fix_written());
    let hidden = served.anonymous || fix_written;
    let mut value = json!({
        "artifact_id": m.memory_id,
        "claim_key": m.claim_key,
        "version": m.version,
        "tip": m.is_tip,
        "workspace_id": m.workspace_id,
        "workspace_path": served.workspace_path,
        "kind": m.kind.as_str(),
        "state": m.status.as_str(),
        // Exactly when the served version is held (ADR-0030 d4).
        "unreviewed": m.status == MemoryStatus::Held,
        // A universe claim names no author outside its authoring key set
        // (ADR-0044 d9).
        "principal": if hidden {
            Value::Null
        } else {
            Value::from(m.author_principal.clone())
        },
        // The authoring key's id, null wherever principal is (ADR-0044 d9;
        // ADR-0070 d5): the user page names the kind of its person's own
        // keys and filters a search by one of them.
        "author_key_id": if hidden {
            Value::Null
        } else {
            Value::from(m.author_key_id.to_string())
        },
        // Admission's scan finding, `class: rule at place`, never the text
        // (ADR-0065 d8; ADR-0070 d5); null wherever principal is, so an
        // anonymous row carries its text and nothing admission recorded of
        // its writing (ADR-0044 d9; #253).
        "scan_finding": if served.anonymous {
            Value::Null
        } else {
            Value::from(m.scan_finding.clone())
        },
        "provenance": if fix_written { "admin_fix" } else { "agent" },
        "simulation_id": Value::Null,
        "self_signed": false,
        "plaintext_digest": m.body_digest,
        "derives_from": m.derives_from,
        "attachments": [],
        // Budget tokens of the body under oml-tc/1, whether or not a budget
        // was sent (retrieval.md token budgets; ADR-0025 d6).
        "tokens": budget_tokens(m.body_bytes),
        "retirement": m.retirement,
        "replaces": served.replaces.map(|r| json!({
            "artifact_id": r.artifact_id,
            "version": r.version,
        })),
        // Held-item expiry is unbuilt (ADR-0025 d13).
        "held_expires_at": Value::Null,
        "created_at": m.created_at.as_str(),
        "promoted_at": m.promoted_at.as_ref().map(|at| at.as_str()),
        "approved_at": approval.map(|a| a.at.as_str()),
        // The reviewing key's attestation and whether it acts for the
        // author's person; no key, name, principal or crew (ADR-0025 d15;
        // ADR-0037 d5; ADR-0055 d7).
        "approver": approval.map(|a| json!({
            "used_by": a.used_by.as_str(),
            "same_user": a.same_user,
            "act": a.act(),
            "confirmed": a.confirmed(),
            "reverted": a.reverted(),
        })),
        // When the version says it holds, as signed (proposed ADR-0059 d2).
        "valid_from": m.valid.from.as_ref().map(ValidEnd::as_str),
        "valid_until": m.valid.until.as_ref().map(ValidEnd::as_str),
        // The media type signed with the version and its title (ADR-0056
        // d1, d12; ADR-0050 d5).
        "format": m.format.media_type,
        "title": m.format.title,
        // The author's declared origin, and the served version's latest
        // source check, from the source alone (ADR-0057 d1, d5).
        "anchor": m.anchor.as_deref().map_or(Value::Null, Anchor::to_json),
        // What kind of source the text came from, as signed (ADR-0063 d3).
        "origin": m.origin_kind.map_or(Value::Null, OriginKind::to_json),
        "stale": source_check(m).and_then(SourceCheck::stale),
        "source_checked": source_check(m).map(source_checked_json),
    });
    // When the author's own rejected or withdrawn version was decided,
    // served to its own key set alone and naming no reviewer; absent on
    // every other read (ADR-0083 d15; ADR-0077 d2; #487).
    if let (Some(at), Some(obj)) = (m.decided_at.as_ref(), value.as_object_mut()) {
        match m.status {
            MemoryStatus::Rejected => {
                obj.insert("rejected_at".to_owned(), json!(at.as_str()));
            }
            MemoryStatus::Withdrawn => {
                obj.insert("withdrawn_at".to_owned(), json!(at.as_str()));
            }
            _ => {}
        }
    }
    // The claim's text, `body` in v0.3.0 and still ADR-0004's storage
    // word (ADR-0039 d7).
    if include_text && let Some(obj) = value.as_object_mut() {
        obj.insert("text".to_owned(), Value::String(m.body.clone()));
    }
    // A guardrail version's own fields, and on a held one the sentence
    // every reader of it is told (proposed ADR-0037 d10, d14).
    if let (Some(fields), Some(obj)) = (m.guardrail.as_deref(), value.as_object_mut()) {
        obj.insert("severity".to_owned(), json!(fields.severity.as_str()));
        obj.insert(
            "rule".to_owned(),
            fields.rule.clone().unwrap_or(Value::Null),
        );
    }
    // A skill's, a document's or a test case's own object, under its kind's
    // name (ADR-0080 d1; ADR-0081 d1; ADR-0086 d1).
    if let (Some(fields), Some(obj)) = (m.kind_fields.as_deref(), value.as_object_mut()) {
        obj.insert(fields.member().to_owned(), fields.to_json());
    }
    // On a held successor, the end approving it gives the version it
    // replaces, shown to a reviewer before the verdict (proposed ADR-0059
    // d4).
    if let (Some(end), Some(obj)) = (&served.replaces_valid_until, value.as_object_mut()) {
        obj.insert("replaces_valid_until".to_owned(), json!(end.as_str()));
    }
    if let (Some(warning), Some(obj)) = (served.load_warning, value.as_object_mut()) {
        obj.insert("load_warning".to_owned(), json!(warning));
    }
    // A release-bound key's fallback item, marked on the item (ADR-0085 D2).
    if served.binding_fallback
        && let Some(obj) = value.as_object_mut()
    {
        obj.insert("binding_fallback".to_owned(), json!("tip"));
    }
    // A `reviewer_tip` key read as latest once its issuer lapsed, marked on
    // the item (ADR-0085 R4 of 2026-12-01).
    if served.reviewer_tip_lapsed
        && let Some(obj) = value.as_object_mut()
    {
        obj.insert("reviewer_tip_lapsed".to_owned(), json!(true));
    }
    // A pinned release since withdrawn, marked on the item (ADR-0085 d6).
    if served.release_withdrawn
        && let Some(obj) = value.as_object_mut()
    {
        obj.insert("withdrawn".to_owned(), json!(true));
    }
    // Every finding stored on the version, on the surfaces a reviewer
    // judges from; absent elsewhere (ADR-0074 d17, d23).
    if let (Some(list), Some(obj)) = (&served.scan_findings, value.as_object_mut()) {
        obj.insert(
            "scan_findings".to_owned(),
            Value::Array(list.iter().map(scan_finding_json).collect()),
        );
    }
    // A held imported version's evidence on the held listing and the named
    // read: the source's verdict (its state and promotion time) and its
    // author's pseudonym and attestation, never the source's text (ADR-0083
    // d11; ADR-0084 d4; ADR-0055 d2).
    // A held version continuing a claim whose versions were all demoted:
    // which, and the fixes that demoted them (ADR-0089 O8; #503).
    if let (Some(c), Some(obj)) = (&served.continues_demoted, value.as_object_mut()) {
        obj.insert(
            "continues_demoted".to_owned(),
            json!({ "versions": c.versions, "fix_ids": c.fix_ids }),
        );
    }
    if let (Some(provenance), Some(obj)) = (&served.import_provenance, value.as_object_mut()) {
        obj.insert(
            "import_provenance".to_owned(),
            import_provenance_json(provenance),
        );
    }
    // What a derived format's claim will be found by, which a reviewer's
    // card shows before the verdict (ADR-0056 d9; ADR-0070 d5).
    if let (Some(found), Some(obj)) = (&m.format.search_text, value.as_object_mut()) {
        obj.insert("search_text".to_owned(), json!(found));
    }
    value
}

/// openapi.yaml `ImportProvenance`: the members of a version's stored
/// `import_provenance` a reviewer reads, each null where the row holds none.
fn import_provenance_json(p: &Value) -> Value {
    let member = |name: &str| p.get(name).cloned().unwrap_or(Value::Null);
    json!({
        "import_id": member("import_id"),
        "source_server_id": member("source_server_id"),
        "source_tenant_id": member("source_tenant_id"),
        "workspace": member("workspace"),
        "artifact_id": member("artifact_id"),
        "version": member("version"),
        "state": member("state"),
        "promoted_at": member("promoted_at"),
        "author": member("author"),
        "conflict": member("conflict"),
    })
}

/// openapi.yaml `GuardrailSet`: the applicable set at the scope node, its
/// digest and cap flag, each served guardrail with its text, rule, depth,
/// verdicts (attestation and time, never a reviewer key) and conflicts, a
/// held one marked `unreviewed` with `effect_inside: ask` and a null
/// `promoted_at`, and the caller's own held guardrails by key and version
/// (proposed ADR-0037 d3, d5, d7; ADR-0080 d10, d14).
pub(crate) fn guardrail_set_json(set: &GuardrailSet) -> Value {
    json!({
        "scope_node": set.scope_node,
        "scope_path": set.scope_path,
        "guardrail_scope": set.guardrail_scope.as_str(),
        "set_digest": set.set_digest,
        "over_cap": set.over_cap,
        "guardrails": set.guardrails.iter().map(|g| marked_fallback(json!({
            "artifact_id": g.artifact_id,
            "claim_key": g.claim_key,
            "version": g.version,
            "workspace_id": g.workspace_id,
            "workspace_path": g.workspace_path,
            "depth": g.depth,
            "severity": g.severity.as_str(),
            "text": g.body,
            "rule": g.rule,
            "tokens": g.tokens,
            "promoted_at": g.promoted_at.as_ref().map(EventTime::as_str),
            "unreviewed": g.unreviewed,
            "effect_inside": g.effect_inside.map(Effect::as_str),
            "verdicts": g.verdicts.iter().map(|v| json!({
                "used_by": v.used_by.as_str(),
                "at": v.at.as_str(),
            })).collect::<Vec<_>>(),
            "conflict": g.conflict,
            // The mark of a guardrail an admin fix serves (ADR-0089 d7).
            "admin_fix": g.fix.map(|f| json!({
                "confirmed": f.confirmed,
                "reverted": f.reverted,
            })),
        }), (g.binding_fallback, g.release_withdrawn, g.reviewer_tip_lapsed))).collect::<Vec<_>>(),
        "own_held": set.own_held.iter().map(|h| json!({
            "claim_key": h.claim_key,
            "version": h.version,
        })).collect::<Vec<_>>(),
    })
}

/// openapi.yaml `SkillSet`: one page of the offered skills, no bodies,
/// each with its command, version, source workspace, depth, the paths it
/// overrides, its approval (null while held) and its resource URI
/// (ADR-0080 d11).
pub(crate) fn skill_set_json(set: &SkillSet) -> Value {
    json!({
        "scope_node": set.scope_node,
        "scope_path": set.scope_path,
        "guardrail_scope": set.guardrail_scope.as_str(),
        "set_digest": set.set_digest,
        "skills": set.skills.iter().map(served_skill_json).collect::<Vec<_>>(),
        "next_cursor": set.next_cursor,
    })
}

/// openapi.yaml `ServedSkill` (ADR-0080 d11; ADR-0077 d1, d5).
pub(crate) fn served_skill_json(s: &oml_app::types::ServedSkill) -> Value {
    marked_fallback(
        json!({
            "artifact_id": s.artifact_id,
            "claim_key": s.claim_key,
            "name": s.name,
            "description": s.description,
            "version": s.version,
            "workspace_path": s.workspace_path,
            "depth": s.depth,
            "overrides": s.overrides,
            "approved_at": s.approved_at.as_ref().map(EventTime::as_str),
            "approver": s.approver.as_ref().map(|a| json!({
                "used_by": a.used_by.as_str(),
                "same_user": a.same_user,
                "act": a.act(),
                "confirmed": a.confirmed(),
                "reverted": a.reverted(),
            })),
            "uri": s.uri,
            "unreviewed": s.unreviewed,
        }),
        (
            s.binding_fallback,
            s.release_withdrawn,
            s.reviewer_tip_lapsed,
        ),
    )
}

/// `binding_fallback: "tip"` on an item a release-bound key is served from a
/// workspace with no published release, `withdrawn: true` on one served
/// from a pinned release since withdrawn, and `reviewer_tip_lapsed: true`
/// on one served to a `reviewer_tip` key read as latest; each absent
/// otherwise (ADR-0085 d6, D2, R4). `marks` is (fallback, withdrawn,
/// lapsed).
fn marked_fallback(mut item: Value, marks: (bool, bool, bool)) -> Value {
    let (fallback, withdrawn, lapsed) = marks;
    if let Some(obj) = item.as_object_mut() {
        if fallback {
            obj.insert("binding_fallback".to_owned(), json!("tip"));
        }
        if withdrawn {
            obj.insert("withdrawn".to_owned(), json!(true));
        }
        if lapsed {
            obj.insert("reviewer_tip_lapsed".to_owned(), json!(true));
        }
    }
    item
}

/// openapi.yaml `RecallBudget`: how the `max_tokens` cut was applied
/// (retrieval.md token budgets; ADR-0025 d7).
fn budget_json(budget: &Budget) -> Value {
    json!({
        "max_tokens": budget.max_tokens,
        "counter": COUNTER_ID,
        "steering_tokens": budget.steering_tokens,
        "used_tokens": budget.used_tokens,
        "truncated": budget.truncated,
        "hits_omitted": budget.hits_omitted,
        "next_hit_tokens": budget.next_hit_tokens,
    })
}

/// openapi.yaml `Edge` with `kind: claim` (http-api.md edges).
fn claim_edge_json(e: &ClaimEdgeProposal) -> Value {
    json!({
        "kind": "claim",
        "edge_id": e.edge_id,
        "from_artifact_id": e.from_artifact_id,
        "to_artifact_id": e.to_artifact_id,
        "label": e.label,
        "state": e.state,
        "proposer_key_id": e.proposer_key_id,
        "ratifier_key_id": e.ratifier_key_id,
    })
}

/// openapi.yaml `Edge` with `kind: brief` (ADR-0046 d7).
fn brief_edge_json(e: &BriefEdgeView) -> Value {
    json!({
        "kind": "brief",
        "edge_id": e.edge_id,
        "from_artifact_id": e.from_artifact_id,
        "to_workspace_id": e.to_workspace_id,
        "label": e.label,
        "state": e.state,
        "proposer_key_id": e.proposer_key_id,
        "ratifier_key_id": e.ratifier_key_id,
    })
}

/// A `kind` the served edge family does not take: `workspace` is designed,
/// anything else unknown; either is `request.validation` naming `/kind`.
fn edge_kind_refused(kind: Option<&str>) -> ApiError {
    let message = match kind {
        Some("workspace") => {
            "kind workspace is designed and not served: claim and brief are".to_owned()
        }
        Some(other) => format!("kind must be claim or brief, not {other:?}"),
        None => "kind is required: claim or brief".to_owned(),
    };
    ApiError::validation(message).with_details(json!({ "field": "/kind" }))
}

/// openapi.yaml `Crew`: a crew record, recorded and not operated
/// (ADR-0026 d8).
fn crew_json(crew: &CrewRecord) -> Value {
    json!({
        "crew_id": crew.crew_id,
        "name": crew.name.as_str(),
        "charter_uri": crew.charter_uri,
        "external_manager": crew.external_manager,
    })
}

/// openapi.yaml `KeyLink`: the key and the user its link names, or `null`
/// once unlinked, and whether that user has yet to accept it (ADR-0085
/// d16, the operator's decision of 2026-11-19).
fn linked_key_json(key: &KeyRecord, user: Option<&Name>, pending: bool) -> Value {
    json!({
        "key_id": key.key_id,
        "name": key.name.as_ref().map(Name::as_str),
        "linked_user": user.map(Name::as_str),
        "pending": pending,
    })
}

/// openapi.yaml `Workspace`: the node, its name, its derived path, its
/// status and the crew record it names, or null when it names none
/// (ADR-0025 d14; ADR-0026 d1, d8).
fn workspace_json(
    workspace: &WorkspaceRecord,
    path: &str,
    crew: Option<&CrewRecord>,
    public: &oml_app::types::PublicFlag,
) -> Value {
    json!({
        "id": workspace.workspace_id,
        "name": workspace.name.as_str(),
        "parent_id": workspace.parent_id,
        "path": path,
        "status": workspace.status.as_str(),
        "crew": crew.map(crew_json),
        "user_root": workspace.user_root,
        // A person's key puts a workspace in progress (ADR-0030 d1, d13).
        "mode": if workspace.in_progress { "in_progress" } else { "standard" },
        // Every reading key of the tenant reads a public node (ADR-0098 d9).
        "public": public_json(public),
    })
}

/// openapi.yaml `PublicFlag`: the value, since when and by which admin act,
/// whether it took effect under `sole_admin`, and, to an admin key on the
/// workspace read, a set that waits on a second admin person (ADR-0098 d9).
fn public_json(public: &oml_app::types::PublicFlag) -> Value {
    let mut value = json!({
        "value": public.value,
        "since": public.since.as_ref().map(|at| at.as_str()),
        "act_id": public.act_id,
        "sole_admin": public.sole_admin,
    });
    if let (Some(act_id), Some(obj)) = (public.pending_act_id, value.as_object_mut()) {
        obj.insert("pending_act_id".to_owned(), json!(act_id));
    }
    value
}

/// openapi.yaml `WorkspaceView`: the `Workspace` fields and the calling key's
/// children, edges, effective verbs and permission epoch (ADR-0025 d14;
/// ADR-0026 d8).
#[must_use]
pub fn workspace_view_json(info: &WorkspaceInfo) -> Value {
    let mut value = workspace_json(
        &info.workspace,
        &info.path,
        info.crew.as_ref(),
        &info.public,
    );
    if let Some(obj) = value.as_object_mut() {
        obj.insert(
            "children".to_owned(),
            info.children
                .iter()
                .map(|c| {
                    json!({
                        "id": c.workspace_id,
                        "path_leaf": c.name.as_str(),
                        "status": c.status.as_str(),
                    })
                })
                .collect(),
        );
        // No workspace edge can exist in this build (ADR-0025 d14).
        obj.insert("edges".to_owned(), json!([]));
        obj.insert(
            "my_effective_verbs".to_owned(),
            json!(info.my_effective_verbs),
        );
        obj.insert("permission_epoch".to_owned(), json!(info.permission_epoch));
        obj.insert("stale_versions".to_owned(), json!(info.stale_versions));
        // Only kinds with an approved claim, keyed by kind (ADR-0082 d10).
        obj.insert(
            "approved_by_kind".to_owned(),
            info.approved_by_kind
                .iter()
                .map(|(kind, n)| (kind.as_str().to_owned(), json!(n)))
                .collect::<serde_json::Map<String, Value>>()
                .into(),
        );
        // The node's in-progress root, itself for a root, null outside
        // (ADR-0030 d13).
        obj.insert(
            "in_progress_root".to_owned(),
            info.in_progress_root.as_ref().map_or(
                Value::Null,
                |r| json!({ "id": r.workspace_id, "name": r.name.as_str() }),
            ),
        );
        obj.insert("policy".to_owned(), info.policy.clone());
        // The node's federation field, beside the policy (ADR-0072 d5).
        obj.insert(
            "federation".to_owned(),
            json!({ "accept_federated": info.federation.accept_federated }),
        );
        obj.insert(
            "pending_transitions".to_owned(),
            info.pending_transitions
                .iter()
                .map(transition_json)
                .collect(),
        );
        let mut brief = json!({
            "items": info
                .brief
                .items
                .iter()
                .map(|m| memory_json(m, true))
                .collect::<Vec<_>>(),
            "budget": budget_json(&info.brief.budget),
        });
        // A `latest` or pinned key's members skipped in a public node with
        // no published release, each named, as recall names them (ADR-0085
        // d6; decision 2 of 2026-11-29); absent when none is.
        if !info.brief.skipped.is_empty()
            && let Some(obj) = brief.as_object_mut()
        {
            obj.insert(
                "skipped".to_owned(),
                info.brief
                    .skipped
                    .iter()
                    .map(|s| {
                        json!({
                            "workspace_id": s.workspace_id,
                            "workspace_path": s.workspace_path,
                            "reason": s.reason,
                        })
                    })
                    .collect(),
            );
        }
        obj.insert("brief".to_owned(), brief);
    }
    value
}

/// One transition in the openapi `Transition` shape: the proposing key only
/// where the read names it, and a ratified row's ratifier
/// (ADR-0046 d3; workspaces.md, the status read).
#[must_use]
pub fn transition_json(t: &oml_app::types::TransitionView) -> Value {
    json!({
        "transition_id": t.transition_id,
        "workspace_id": t.workspace_id,
        "from": t.from.as_str(),
        "to": t.to.as_str(),
        "state": t.state.as_str(),
        "proposed_by_key_id": t.proposed_by_key_id,
        "ratified_by_key_id": Value::Null,
        "proposed_at": t.proposed_at.as_str(),
        "proposed_by": proposed_by_json(t.proposed_by.as_ref()),
    })
}

/// `proposed_by` as the reads serve it: `{id, name}` to a key of the
/// proposer's person, else null (ADR-0095, amendment of 2026-11-24).
fn proposed_by_json(by: Option<&oml_app::types::ProposedBy>) -> Value {
    by.map_or(
        Value::Null,
        |by| json!({ "id": by.key_id, "name": by.name.as_ref().map(|n| n.as_str()) }),
    )
}

/// A brief edge as `GET /v2/edges?kind=brief` lists it: the edge, and for a
/// pending one `proposed_at` and `proposed_by` (ADR-0095 d6 as amended
/// 2026-11-24).
fn listed_brief_edge_json(listed: &oml_app::types::BriefEdgeListed) -> Value {
    let mut value = brief_edge_json(&listed.edge);
    if let (Some(at), Some(obj)) = (&listed.proposed_at, value.as_object_mut()) {
        obj.insert("proposed_at".to_owned(), json!(at.as_str()));
        obj.insert(
            "proposed_by".to_owned(),
            proposed_by_json(listed.proposed_by.as_ref()),
        );
    }
    value
}

/// The event-catalog envelope as the tail serves it (digest-only payloads by
/// construction — the journal never stored plaintext), with the actor named
/// only to a key in its own key set and the payload as the app serves it
/// (http-api.md events tail; ADR-0025 d15).
#[must_use]
pub fn event_json(tailed: &TailedEvent) -> Value {
    let e = &tailed.event;
    let (principal, api_key_id) = if tailed.names_actor {
        (json!(e.envelope.principal), json!(e.envelope.api_key_id))
    } else {
        (Value::Null, Value::Null)
    };
    json!({
        "seq": e.envelope.seq,
        "event_id": e.envelope.event_id,
        "event_type": e.envelope.event_type,
        "prev_hash": e.envelope.prev_hash.to_prefixed(),
        "hash": e.hash.to_prefixed(),
        "sig": hex::encode(e.sig.to_bytes()),
        "principal": principal,
        "api_key_id": api_key_id,
        "at": e.envelope.at.as_str(),
        "payload": tailed.payload,
    })
}

/// A relevance or floor, held as `f32`, printed as the decimal it was set
/// or scored as: six places, where the widening to `f64` would print
/// `0.004999999888241291` for 0.005 (ADR-0053 d7).
fn relevance(value: f32) -> f64 {
    (f64::from(value) * 1e6).round() / 1e6
}

#[cfg(test)]
mod tests {
    use super::*;
    use oml_app::domain::access::Grant;

    /// A `reviewer_tip` key read as latest once its issuer lapsed is served
    /// each item marked `reviewer_tip_lapsed: true`, beside the other marks,
    /// and an item served otherwise carries none of them (ADR-0085 R4).
    #[test]
    fn a_lapsed_reviewer_tip_keys_items_are_marked_reviewer_tip_lapsed() {
        let marked = super::marked_fallback(json!({"artifact_id": "a"}), (false, false, true));
        assert_eq!(marked["reviewer_tip_lapsed"], json!(true));
        assert!(marked.get("binding_fallback").is_none());
        let plain = super::marked_fallback(json!({"artifact_id": "a"}), (false, false, false));
        assert!(plain.get("reviewer_tip_lapsed").is_none());
        assert!(plain.get("withdrawn").is_none());
    }

    /// openapi.yaml `WhoamiGrant`: a grant as `whoami` serves it carries
    /// its id, node, role and epoch and never its per-grant deny masks,
    /// which name subtrees the key may not read through it (ADR-0039 d15).
    #[test]
    fn whoami_serves_a_grant_without_its_deny_masks() {
        let sealed = Uuid::from_u128(7);
        let record = GrantRecord {
            grant: Grant {
                grant_id: Uuid::from_u128(1),
                node: Uuid::from_u128(2),
                role: Role::Submitter,
                deny: vec![sealed],
                covers: Covers::Subtree,
                create: false,
            },
            epoch: 41,
        };
        assert_eq!(
            whoami_grant_json(&record),
            json!({
                "grant_id": Uuid::from_u128(1),
                "workspace_node_id": Uuid::from_u128(2),
                "role": "submitter",
                "covers": "subtree",
                "epoch": 41,
            })
        );
    }
}
