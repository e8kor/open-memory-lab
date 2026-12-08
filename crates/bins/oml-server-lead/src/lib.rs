//! The lead composition pieces (workspace-plan.md: binaries are thin
//! compositions): configuration (oml.toml + `OML_` environment,
//! configuration.md), the role-split boot (ADR-0034 d4, d5), the kms-file
//! keyring (ADR-0023 d4), the runtime clock/id/scanner adapters, the
//! client document fetcher under its caps (ADR-0031 d5), the
//! startup fork check (ADR-0002 d7), the
//! startup naming and names check (ADR-0026 d11), and the start and state
//! constructors the integration tests share with `main`.

#[cfg(feature = "e2e-sign-in")]
pub mod e2e;
pub mod host;
pub mod journal_verify;
pub mod objects;
pub mod otlp;
pub mod timed;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use sqlx::Row;
use sqlx::postgres::PgPool;
use uuid::Uuid;

use axum::Router;
use oml_app::App;
use oml_app::domain::oauth::Issuer;
use oml_app::domain::web::Provider;
use oml_app::domain::{EventTime, KeySet};
use oml_app::ed25519_dalek::{Signature, Signer as _, SigningKey, VerifyingKey};
use oml_app::oauth_fetch::CappedFetcher;
use oml_app::ports::{
    AdmissionEnvelope, Clock, DocumentFetcher, IdGen, KeyringError, KeyringStore, Retriever as _,
    ScanOutcome, Scanner, Signer,
};
use oml_app::search::{Pipeline, SearchConfig};
use oml_app::types::AssignedNames;
use oml_fetch::PinnedFetcher;
use oml_fetch::signin::{ClientCredentials, ProviderClients};
use oml_pg::telemetry::PgTelemetry;
use oml_pg::{
    ForkCheckError, PgStore, RoleSplitCheckError, RoleSplitError, RoleSplitReason,
    role_split_postflight, role_split_preflight,
};
use oml_transport_http::session::WebClient;
use oml_transport_http::traffic::{ScopeObserver, Traffic, TrustedProxies};
use oml_transport_http::web::WebPages;
use oml_transport_http::{ApiState, BuildInfo, DbPing, time::system_event_time};

use crate::timed::Timed;

// ---------------------------------------------------------------------------
// Configuration: defaults < file < environment (configuration.md)
// ---------------------------------------------------------------------------

/// The boot-configuration slice this composition reads (configuration.md
/// per-binary table: `postgres.*`, `kms.*`, `server.listen`, `oauth.issuer`;
/// `server.role` is not accepted in standalone — a standalone node is always
/// the lead).
#[derive(Debug, Clone, PartialEq)]
pub struct Config {
    /// The serving role's URL, which the lead serves under (ADR-0034 d2, d4).
    pub postgres_url: String,
    /// The owner's URL, which the lead migrates under and opens again only
    /// for a new tenant's partition DDL (ADR-0034 d2, d4, d11).
    pub postgres_owner_url: String,
    pub listen: String,
    pub keyring_path: PathBuf,
    /// `oauth.issuer`, the public origin the connection flow is built from;
    /// unset, the OAuth routes do not exist and no connect code is minted
    /// (ADR-0031 d1).
    pub oauth_issuer: Option<Issuer>,
    /// `server.trusted_proxies`: the peers whose `X-Forwarded-For` the
    /// request line reads the client address from; empty, none
    /// (ADR-0042 d7).
    pub trusted_proxies: TrustedProxies,
    /// `server.metrics_listen`: the address of the listener that serves
    /// `GET /metrics` alone; unset, none binds (ADR-0042 d11).
    pub metrics_listen: Option<std::net::SocketAddr>,
    /// `server.otlp_endpoint`: the collector spans are exported to; unset,
    /// none are (ADR-0042 d13).
    pub otlp_endpoint: Option<otlp::Endpoint>,
    /// `server.shared`: the server's admins are not its callers', which
    /// whoami reports so `oml sync` asks consent; `false` when unset
    /// (ADR-0076 d9).
    pub shared: bool,
    /// `web.google.client_id` and `web.google.client_secret`: Google
    /// sign-in, on when both are set (ADR-0045 d17).
    pub web_google: Option<ClientCredentials>,
    /// `web.github.client_id` and `web.github.client_secret`: GitHub
    /// sign-in, on when both are set (ADR-0045 d17).
    pub web_github: Option<ClientCredentials>,
    /// `web.client_secret`: the identity `oml-web` proves to present a
    /// capacity credential; unset, every capacity credential is refused
    /// and the doctor warns (ADR-0070 d2). Never logged.
    pub web_client: WebClient,
    /// `brief.max_tokens`: the budget a workspace's brief is cut to, in
    /// budget tokens; 400 when unset, unmeasured (ADR-0046 d8; #145).
    pub brief_max_tokens: u64,
    /// `signup.*` and `quota.*`: open sign-up, its tenant, issuer and
    /// terms, and the per-person limits; `None` in allowlist mode
    /// (ADR-0068 d1).
    pub signup: Option<oml_app::types::SignupPolicy>,
    /// `quota.*`: the `default` profile, each profile `quota.profiles`
    /// names, and the profile a sign-up account starts on (ADR-0071 d5).
    pub quota_profiles: oml_app::types::QuotaProfiles,
    /// `search.enabled` and `search.default`: the pipelines served and the
    /// default (ADR-0049 d4), with `search.rerank.depth` and
    /// `search.rerank.floor` (ADR-0053 d4, d6).
    pub search: SearchConfig,
    /// `search.rerank.*`: the model a reranking pipeline loads and how it
    /// is served (ADR-0053 d3, d5).
    pub rerank: RerankSettings,
    /// `search.sparse.*`: where the learned sparse model's files are,
    /// whether the lead may fetch them, and its pool (ADR-0052 d14).
    pub sparse: SparseSettings,
    /// `storage.url`, `uploads.max_bytes` and `uploads.tenant_max_bytes`:
    /// where upload parts are kept and the two limits (ADR-0004 d3, as
    /// amended 2026-11-17).
    pub uploads: UploadSettings,
    /// `operator.token_dir`: where each start writes the tenants' operator
    /// tokens, 0600 in a 0700 directory; `oml-operator` when unset
    /// (ADR-0097 d19; answer 13).
    pub operator_token_dir: PathBuf,
    /// `journal.previous_public_key` with `journal.previous_key_cross_sig`:
    /// the journal key before the keyring's, whose chains the start
    /// journals the rotation on (ADR-0002, the amendment of 2026-12-03,
    /// d7c); `None` when unset.
    pub previous_journal_key: Option<oml_app::app::PreviousJournalKey>,
    /// `mail.host`, `mail.port` and `mail.from`: the one local relay the
    /// recovery and settlement emails go to; `None` when unset, and doctor
    /// warns `notice.mail_unconfigured` (ADR-0097 d20; answer 14).
    pub mail: Option<host::SmtpRelay>,
}

/// The upload sessions' settings (ADR-0004 d3, as amended 2026-11-17).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UploadSettings {
    /// The directory `storage.url` names; `oml-objects` by default.
    pub storage_dir: PathBuf,
    /// `uploads.max_bytes`: 1 GiB by default.
    pub max_bytes: u64,
    /// `uploads.tenant_max_bytes`: 4 GiB by default.
    pub tenant_max_bytes: u64,
}

impl Default for UploadSettings {
    fn default() -> Self {
        Self {
            storage_dir: PathBuf::from(objects::DEFAULT_STORAGE_URL),
            max_bytes: oml_app::domain::upload::DEFAULT_MAX_BYTES,
            tenant_max_bytes: oml_app::domain::upload::DEFAULT_TENANT_MAX_BYTES,
        }
    }
}

/// `storage.url` and `uploads.*` (configuration.md; ADR-0004 d3, as amended
/// 2026-11-17): a scheme other than a local directory, and a limit that is
/// not a positive whole number of bytes, stop the start.
fn upload_settings(lookup: &dyn Fn(&str) -> Option<String>) -> Result<UploadSettings, ConfigError> {
    let storage_dir = objects::storage_dir(
        lookup(KEY_STORAGE_URL)
            .as_deref()
            .unwrap_or(objects::DEFAULT_STORAGE_URL),
    )
    .map_err(ConfigError::Invalid)?;
    let bytes = |key: &str, default: u64| match lookup(key) {
        None => Ok(default),
        Some(value) => value
            .trim()
            .parse::<u64>()
            .ok()
            .filter(|n| *n > 0)
            .ok_or_else(|| {
                ConfigError::Invalid(format!(
                    "{key} {value:?} is not a positive whole number of bytes (configuration.md)"
                ))
            }),
    };
    Ok(UploadSettings {
        storage_dir,
        max_bytes: bytes(
            KEY_UPLOADS_MAX_BYTES,
            oml_app::domain::upload::DEFAULT_MAX_BYTES,
        )?,
        tenant_max_bytes: bytes(
            KEY_UPLOADS_TENANT_MAX_BYTES,
            oml_app::domain::upload::DEFAULT_TENANT_MAX_BYTES,
        )?,
    })
}

/// `search.sparse.*` (configuration.md; ADR-0052 d14): the model directory,
/// the fetch, and the encoder's own threads. A deployment serving no sparse
/// pipeline reads none of it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SparseSettings {
    pub model_dir: Option<PathBuf>,
    pub fetch: bool,
    pub threads: usize,
}

/// `search.sparse.threads`'s default: two of an 8-vCPU host's cores, as
/// the reranker's (ADR-0052 d14; ADR-0053 d5).
pub const DEFAULT_SPARSE_THREADS: usize = 2;

/// How many versions of one tenant the encoder takes per pass (ADR-0052
/// d15).
pub const SPARSE_PASS_PER_TENANT: usize = 16;

/// The shortest wait after a pass that found nothing; each idle pass in a
/// row doubles it up to [`SPARSE_IDLE_MAX_SECONDS`], and a pass with work
/// resets it, so an idle encoder costs one read every half minute
/// (ADR-0052 d15; MEDIUM-3 on review).
pub const SPARSE_IDLE_SECONDS: u64 = 1;

/// The longest wait between idle passes.
pub const SPARSE_IDLE_MAX_SECONDS: u64 = 30;

/// How often the backlog gauge is read while the passes find nothing; a
/// pass with work reads it after itself.
pub const SPARSE_GAUGE_SECONDS: u64 = 30;

impl Default for SparseSettings {
    fn default() -> Self {
        Self {
            model_dir: None,
            fetch: false,
            threads: DEFAULT_SPARSE_THREADS,
        }
    }
}

/// Loads the learned sparse encoder a configuration's sparse pipelines
/// read, or `None` when it serves none, which then reads no file and
/// fetches nothing: the missing files fetched first when
/// `search.sparse.fetch` allows it, then every file checked against its
/// pinned digest (ADR-0052 d14, d16). Blocking: it reads the model's files.
///
/// # Errors
///
/// The model's file or fetch refusal, naming the file and the remedy; a
/// sparse pipeline never falls back to another (ADR-0052 d16).
pub fn load_sparse(
    search: &SearchConfig,
    settings: &SparseSettings,
    get: impl Fn(&str) -> Result<Vec<u8>, String>,
) -> Result<Option<Arc<dyn oml_app::ports::SparseEncoder>>, String> {
    if !search.needs_sparse() {
        return Ok(None);
    }
    let spec = oml_rerank::DOC_V3_DISTILL;
    let model_dir = settings.model_dir.as_deref().ok_or_else(|| {
        "search.sparse.model_dir is unset and no state directory is known (STATE_DIRECTORY, XDG_STATE_HOME or HOME): set an absolute search.sparse.model_dir".to_owned()
    })?;
    if settings.fetch {
        let fetched =
            oml_rerank::fetch_sparse_missing(model_dir, &spec, get).map_err(|e| e.to_string())?;
        if !fetched.is_empty() {
            tracing::info!(
                event = "sparse_model_fetched",
                model = spec.name,
                files = fetched.join(","),
                "fetched the sparse encoder's files at its pinned revision"
            );
        }
    }
    #[cfg(feature = "rerank")]
    {
        let model = oml_rerank::SparseModel::load(model_dir, &spec, settings.threads)
            .map_err(|e| e.to_string())?;
        Ok(Some(Arc::new(model)))
    }
    #[cfg(not(feature = "rerank"))]
    {
        oml_rerank::check_sparse_files(model_dir, &spec).map_err(|e| e.to_string())?;
        Err("search.enabled names a sparse pipeline and this lead was built without its local models (the rerank feature)".to_owned())
    }
}

/// The encoder task (ADR-0052 d15): a pass over every tenant's due
/// versions, at once again while a pass finds work, else after
/// [`SPARSE_IDLE_SECONDS`]; each pass's counts to the metrics, and the
/// backlog after it. A failed pass is logged and never stops the lead or
/// the next pass.
pub fn spawn_sparse_encoder(
    store: PgStore,
    encoder: Arc<dyn oml_app::ports::SparseEncoder>,
    metrics: Arc<oml_transport_http::traffic::Metrics>,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut idle = SPARSE_IDLE_SECONDS;
        let mut gauged: Option<std::time::Instant> = None;
        loop {
            let busy = match oml_app::app::encode_sparse_pass(
                &store,
                encoder.as_ref(),
                SPARSE_PASS_PER_TENANT,
            )
            .await
            {
                Ok(pass) => {
                    metrics.sparse_pass(pass.written, pass.failed, pass.parked);
                    if pass.failed > 0 {
                        tracing::warn!(
                            event = "sparse_encode_failed",
                            failed = pass.failed,
                            parked = pass.parked,
                            "versions failed to encode; they stay queued with their reason, and one failing too often is parked (search_sparse_queue.last_error, parked_at)"
                        );
                    }
                    pass.busy()
                }
                Err(e) => {
                    tracing::error!(event = "sparse_pass_failed", reason = %e, "the sparse encoder's pass failed; the next pass retries");
                    false
                }
            };
            // After every pass with work, so the gauge falls to zero as the
            // queue drains, and every half minute while idle.
            if busy || gauged.is_none_or(|t| t.elapsed().as_secs() >= SPARSE_GAUGE_SECONDS) {
                if let Ok(waiting) = store.sparse_backlog().await {
                    metrics.sparse_backlog(waiting);
                }
                gauged = Some(std::time::Instant::now());
            }
            if busy {
                idle = SPARSE_IDLE_SECONDS;
            } else {
                tokio::time::sleep(std::time::Duration::from_secs(idle)).await;
                idle = (idle * 2).min(SPARSE_IDLE_MAX_SECONDS);
            }
        }
    })
}

/// `search.rerank.*` beyond the policy the core reads (configuration.md;
/// ADR-0053 d3, d5): which pinned model, where its files are, whether the
/// lead may fetch the missing ones at start, and the cap and deadline.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RerankSettings {
    pub model: oml_rerank::ModelSpec,
    pub model_dir: Option<PathBuf>,
    pub fetch: bool,
    pub limits: oml_rerank::Limits,
}

/// `search.rerank.max_concurrent`'s default (ADR-0053 d5).
pub const DEFAULT_RERANK_MAX_CONCURRENT: usize = 2;

/// `search.rerank.threads`'s default: two of an 8-vCPU host's cores, the
/// rest left to tokio's workers and PostgreSQL (ADR-0053 d5).
pub const DEFAULT_RERANK_THREADS: usize = 2;

/// `search.rerank.max_tokens`'s default: 256, half the model's window.
/// Measured: the recall eval's claims rank the same at 256 as at 512, and
/// SciFact's abstracts rerank 2.6 times faster for 0.001 nDCG@10
/// (ADR-0053 d4).
pub const DEFAULT_RERANK_MAX_TOKENS: usize = 256;

/// The shortest `search.rerank.max_tokens`: room for a query's share and a
/// passage.
const MIN_RERANK_MAX_TOKENS: u64 = 64;

/// The model directory under the process's state directory: systemd's
/// `STATE_DIRECTORY`, else `$XDG_STATE_HOME/oml`, else
/// `$HOME/.local/state/oml`, each only when absolute; never the working
/// directory (ADR-0053 d3).
fn state_model_dir(env: &dyn Fn(&str) -> Option<String>, model: &str) -> Option<PathBuf> {
    let absolute = |v: String| Some(PathBuf::from(v)).filter(|p| p.is_absolute());
    let state = env("STATE_DIRECTORY")
        .and_then(|v| v.split(':').next().map(ToOwned::to_owned))
        .and_then(absolute)
        .or_else(|| {
            env("XDG_STATE_HOME")
                .and_then(absolute)
                .map(|p| p.join("oml"))
        })
        .or_else(|| {
            env("HOME")
                .and_then(absolute)
                .map(|p| p.join(".local/state/oml"))
        })?;
    Some(state.join("models").join(model))
}

/// `search.rerank.timeout_ms`'s default (ADR-0053 d5).
pub const DEFAULT_RERANK_TIMEOUT_MS: u64 = 1_000;

impl Default for RerankSettings {
    fn default() -> Self {
        let model = oml_rerank::MINILM_L6;
        Self {
            model,
            model_dir: None,
            fetch: false,
            limits: oml_rerank::Limits {
                max_concurrent: DEFAULT_RERANK_MAX_CONCURRENT,
                threads: DEFAULT_RERANK_THREADS,
                max_tokens: DEFAULT_RERANK_MAX_TOKENS,
                timeout: std::time::Duration::from_millis(DEFAULT_RERANK_TIMEOUT_MS),
            },
        }
    }
}

/// The largest model file the lead fetches: the pinned weights are about
/// 91 MB, so anything far larger is not the pinned file.
const MODEL_FILE_MAX_BYTES: u64 = 256 * 1024 * 1024;

/// Fetches one pinned model file over HTTPS, following the repository's
/// redirect to its storage; the caller checks the digest (ADR-0053 d3).
///
/// # Errors
///
/// The transport's failure or a status other than 200, named.
pub fn fetch_model_file(url: &str) -> Result<Vec<u8>, String> {
    use std::io::Read as _;
    let response = ureq::get(url)
        .timeout(std::time::Duration::from_secs(300))
        .call()
        .map_err(|e| e.to_string())?;
    let mut bytes = Vec::new();
    response
        .into_reader()
        .take(MODEL_FILE_MAX_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() as u64 > MODEL_FILE_MAX_BYTES {
        return Err(format!(
            "the answer is larger than {MODEL_FILE_MAX_BYTES} bytes, so not the pinned file; nothing was written"
        ));
    }
    Ok(bytes)
}

/// Loads the reranker a configuration's reranking pipelines call, or
/// `None` when it serves none: the missing files fetched first when
/// `search.rerank.fetch` allows it, through `get`, then every file checked
/// against its pinned digest (ADR-0053 d3, d8). Blocking: it reads the
/// model's files.
///
/// # Errors
///
/// The model's file or fetch refusal, naming the file and the remedy.
pub fn load_reranker(
    search: &SearchConfig,
    settings: &RerankSettings,
    get: impl Fn(&str) -> Result<Vec<u8>, String>,
) -> Result<Option<Arc<dyn oml_app::ports::Reranker>>, String> {
    if !search.needs_reranker() {
        return Ok(None);
    }
    let model_dir = settings.model_dir.as_deref().ok_or_else(|| {
        "search.rerank.model_dir is unset and no state directory is known (STATE_DIRECTORY, XDG_STATE_HOME or HOME): set an absolute search.rerank.model_dir".to_owned()
    })?;
    if settings.fetch {
        let fetched = oml_rerank::fetch_missing(model_dir, &settings.model, get)
            .map_err(|e| e.to_string())?;
        if !fetched.is_empty() {
            tracing::info!(
                event = "rerank_model_fetched",
                model = settings.model.name,
                files = fetched.join(","),
                "fetched the reranker's files at its pinned revision"
            );
        }
    }
    #[cfg(feature = "rerank")]
    {
        let model = oml_rerank::CrossEncoder::load(model_dir, &settings.model, settings.limits)
            .map_err(|e| e.to_string())?;
        Ok(Some(Arc::new(model)))
    }
    #[cfg(not(feature = "rerank"))]
    {
        let _ = model_dir;
        Err("search.enabled names a reranking pipeline and this lead was built without its rerank feature".to_owned())
    }
}

/// `search.enabled`'s default: the pipelines that need no extension.
/// `keyword-all`, which the recall eval runs for comparison, and
/// `bm25-trigram`, which needs `pg_trgm`, are served only where a
/// deployment enables them, so a database without the extension starts
/// (configuration.md search.enabled; ADR-0049 d4, d12). `bm25` stays
/// served beside `bm25-postings`: it is the postings' fallback statement
/// and their comparison (ADR-0052 d9).
pub const DEFAULT_SEARCH_ENABLED: [Pipeline; 3] =
    [Pipeline::KeywordAny, Pipeline::Bm25, Pipeline::Bm25Postings];

/// `search.default`'s default: `bm25-postings`, moved from `bm25` by
/// ADR-0052 d9's evidence, measured on the build that ships it (66979b4,
/// 2026-11-05): `bm25`'s recall-eval gate passes with `bm25`'s own
/// success@1 0.826 and success@5 0.934; nDCG@10, R@20 and R@100 equal
/// `bm25`'s on SciFact, NFCorpus and LoCoMo; and the p95 at 99,721 readable
/// rows, universe scope, is 25.5 ms against `bm25`'s 485 ms
/// (bench/scale/REPORT.md; eval/bench/REPORT.md).
pub const DEFAULT_SEARCH_PIPELINE: Pipeline = Pipeline::Bm25Postings;

/// The search settings of a deployment that sets none.
#[must_use]
pub fn default_search() -> SearchConfig {
    SearchConfig::new(&DEFAULT_SEARCH_ENABLED, DEFAULT_SEARCH_PIPELINE)
        .expect("the default pipeline is among the default enabled set")
}

/// Why a configuration is refused: `postgres.owner_url` unset is the role
/// split's `owner_url_missing`, named as the boot's other refusals are
/// (ADR-0034 d5); anything else is a configuration that does not load.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ConfigError {
    #[error(transparent)]
    RoleSplit(#[from] RoleSplitError),
    #[error("{0}")]
    Invalid(String),
}

const KEY_POSTGRES_URL: &str = "postgres.url";
const KEY_POSTGRES_OWNER_URL: &str = "postgres.owner_url";
const KEY_LISTEN: &str = "server.listen";
const KEY_KMS_ADAPTER: &str = "kms.adapter";
const KEY_KEYRING_PATH: &str = "kms.keyring_path";
const KEY_OAUTH_ISSUER: &str = "oauth.issuer";
const KEY_TRUSTED_PROXIES: &str = "server.trusted_proxies";
const KEY_METRICS_LISTEN: &str = "server.metrics_listen";
const KEY_OTLP_ENDPOINT: &str = "server.otlp_endpoint";
const KEY_SERVER_SHARED: &str = "server.shared";
const KEY_WEB_GOOGLE_CLIENT_ID: &str = "web.google.client_id";
const KEY_WEB_GOOGLE_CLIENT_SECRET: &str = "web.google.client_secret";
const KEY_WEB_GITHUB_CLIENT_ID: &str = "web.github.client_id";
const KEY_WEB_GITHUB_CLIENT_SECRET: &str = "web.github.client_secret";
const KEY_WEB_CLIENT_SECRET: &str = "web.client_secret";
const KEY_WEB_CLIENT_SECRET_FILE: &str = "web.client_secret_file";
const KEY_WEB_CLIENT_SECRET_PREVIOUS: &str = "web.client_secret_previous";
const KEY_WEB_CLIENT_SECRET_PREVIOUS_FILE: &str = "web.client_secret_previous_file";
const KEY_WEB_CLIENT_SECRET_PREVIOUS_UNTIL: &str = "web.client_secret_previous_until";
const KEY_WEB_CLIENT_CA: &str = "web.client_ca";
const KEY_WEB_CLIENT_SUBJECT: &str = "web.client_subject";

/// The shortest `web.client_secret` the lead accepts: 32 characters, the
/// length of a 192-bit secret in base64, chosen, not measured; `oml-web`'s
/// rule, from the leaf both link.
pub const WEB_CLIENT_SECRET_MIN: usize = oml_web_credential::CLIENT_SECRET_MIN;

/// The longest a previous web client secret stays accepted after the
/// lead's start: seven days, long enough to roll `oml-web` over a weekend
/// and short enough that a forgotten one closes itself (#230). Chosen, not
/// measured.
pub const WEB_CLIENT_ROTATION_MAX_US: i64 = 7 * 86_400 * 1_000_000;
const KEY_BRIEF_MAX_TOKENS: &str = "brief.max_tokens";
const KEY_CATALOG_COUNT_CAP: &str = "catalog.count_cap";
const KEY_STORAGE_URL: &str = "storage.url";
const KEY_UPLOADS_MAX_BYTES: &str = "uploads.max_bytes";
const KEY_UPLOADS_TENANT_MAX_BYTES: &str = "uploads.tenant_max_bytes";
const KEY_SIGNUP_MODE: &str = "signup.mode";
const KEY_SIGNUP_TENANT: &str = "signup.tenant";
const KEY_SIGNUP_ISSUER: &str = "signup.issuer";
const KEY_SIGNUP_TERMS_VERSION: &str = "signup.terms_version";
const KEY_SIGNUP_TERMS_URL: &str = "signup.terms_url";
const KEY_SIGNUP_PRIVACY_URL: &str = "signup.privacy_url";
const KEY_SIGNUP_PER_IP_PER_HOUR: &str = "signup.per_ip_per_hour";
const KEY_QUOTA_PROFILES: &str = "quota.profiles";
const KEY_QUOTA_SIGNUP_PROFILE: &str = "quota.signup_profile";
const KEY_SEARCH_ENABLED: &str = "search.enabled";
const KEY_SEARCH_DEFAULT: &str = "search.default";
const KEY_RERANK_MODEL: &str = "search.rerank.model";
const KEY_RERANK_MODEL_DIR: &str = "search.rerank.model_dir";
const KEY_RERANK_FETCH: &str = "search.rerank.fetch";
/// Whether a recall may ask for its per-stage timings (ADR-0049 d14).
const KEY_SEARCH_TIMINGS: &str = "search.timings";
const KEY_RERANK_DEPTH: &str = "search.rerank.depth";
const KEY_RERANK_FLOOR: &str = "search.rerank.floor";
const KEY_RERANK_MAX_CONCURRENT: &str = "search.rerank.max_concurrent";
const KEY_RERANK_TIMEOUT_MS: &str = "search.rerank.timeout_ms";
const KEY_RERANK_THREADS: &str = "search.rerank.threads";
const KEY_RERANK_MAX_TOKENS: &str = "search.rerank.max_tokens";
const KEY_SPARSE_MODEL_DIR: &str = "search.sparse.model_dir";
const KEY_SPARSE_FETCH: &str = "search.sparse.fetch";
const KEY_SPARSE_THREADS: &str = "search.sparse.threads";
const KEY_OPERATOR_TOKEN_DIR: &str = "operator.token_dir";
const KEY_JOURNAL_PREVIOUS_PUBLIC_KEY: &str = "journal.previous_public_key";
const KEY_JOURNAL_PREVIOUS_KEY_CROSS_SIG: &str = "journal.previous_key_cross_sig";
const KEY_MAIL_HOST: &str = "mail.host";
const KEY_MAIL_PORT: &str = "mail.port";
const KEY_MAIL_FROM: &str = "mail.from";

/// `mail.host`, `mail.port` and `mail.from` (ADR-0097 d20; answer 14):
/// none set, no relay; a host and a sender, the relay, on port 25 unless
/// `mail.port` names another. One without the other, a port with neither,
/// a host that is not one name or address, or a sender that is not an
/// address stops the start.
fn mail_relay(
    lookup: &dyn Fn(&str) -> Option<String>,
) -> Result<Option<host::SmtpRelay>, ConfigError> {
    let set = |key: &str| lookup(key).filter(|v| !v.trim().is_empty());
    let (host, port, from) = (set(KEY_MAIL_HOST), set(KEY_MAIL_PORT), set(KEY_MAIL_FROM));
    let (host, from) = match (host, from) {
        (None, None) if port.is_none() => return Ok(None),
        (Some(host), Some(from)) => (host, from),
        _ => {
            return Err(ConfigError::Invalid(format!(
                "{KEY_MAIL_HOST} and {KEY_MAIL_FROM} are set together or not at all (configuration.md)"
            )));
        }
    };
    let host = host.trim().to_owned();
    if host
        .chars()
        .any(|c| c.is_whitespace() || c.is_control() || c == '/')
    {
        return Err(ConfigError::Invalid(format!(
            "{KEY_MAIL_HOST} {host:?} is not a host name or address (configuration.md)"
        )));
    }
    let port = match port {
        None => 25,
        Some(value) => value
            .trim()
            .parse::<u16>()
            .ok()
            .filter(|p| *p > 0)
            .ok_or_else(|| {
                ConfigError::Invalid(format!(
                    "{KEY_MAIL_PORT} {value:?} is not a port from 1 to 65535 (configuration.md)"
                ))
            })?,
    };
    let from = oml_app::domain::web::Email::parse(from.trim()).map_err(|_| {
        ConfigError::Invalid(format!(
            "{KEY_MAIL_FROM} is not an email address (configuration.md)"
        ))
    })?;
    Ok(Some(host::SmtpRelay { host, port, from }))
}

/// A secret from `key` or, instead, the owner-only file `file_key` names
/// (#230): both set stops the start, and the secret passes the rule both
/// processes apply, `oml_web_credential::client_secret_refusal`. No error
/// carries the value.
fn web_secret(
    lookup: &impl Fn(&str) -> Option<String>,
    key: &str,
    file_key: &str,
) -> Result<Option<String>, ConfigError> {
    let secret = match (
        lookup(key).filter(|v| !v.is_empty()),
        lookup(file_key).filter(|v| !v.trim().is_empty()),
    ) {
        (Some(_), Some(_)) => {
            return Err(ConfigError::Invalid(format!(
                "{file_key} is set beside {key}; set one (ADR-0070 d2)"
            )));
        }
        (None, None) => return Ok(None),
        (Some(secret), None) => secret,
        (None, Some(path)) => oml_web_credential::read_secret_file(Path::new(path.trim()))
            .map_err(|why| ConfigError::Invalid(format!("{file_key}: {why} (ADR-0070 d2)")))?,
    };
    match oml_web_credential::client_secret_refusal(&secret) {
        None => Ok(Some(secret)),
        Some(why) => Err(ConfigError::Invalid(format!("{key} {why} (ADR-0070 d2)"))),
    }
}

/// `oml-web`'s client identity (ADR-0070 d2): `web.client_secret`, or the
/// owner-only file `web.client_secret_file` names, passing
/// `oml_web_credential`'s rule; during a rotation also
/// `web.client_secret_previous` (or its `_file`) until
/// `web.client_secret_previous_until`, an instant at most
/// [`WEB_CLIENT_ROTATION_MAX_US`] after `now_us` (#230). Mutual TLS
/// (`web.client_ca` with `web.client_subject`) needs the lead to terminate
/// TLS on the listener `oml-web` reaches, which this build does not, so
/// either stops the start naming the setting rather than accepting an
/// identity no request can prove.
fn web_client(
    lookup: &impl Fn(&str) -> Option<String>,
    now_us: i64,
) -> Result<WebClient, ConfigError> {
    if let Some(key) = [KEY_WEB_CLIENT_CA, KEY_WEB_CLIENT_SUBJECT]
        .into_iter()
        .find(|k| lookup(k).is_some_and(|v| !v.is_empty()))
    {
        return Err(ConfigError::Invalid(format!(
            "{key} is set: mutual TLS needs the lead to terminate TLS on the listener oml-web reaches, which this build does not; set {KEY_WEB_CLIENT_SECRET} instead (ADR-0070 d2)"
        )));
    }
    // Set and empty is a template that lost its secret, not a choice to
    // run without oml-web (#262).
    if lookup(KEY_WEB_CLIENT_SECRET).is_some_and(|v| v.is_empty()) {
        return Err(ConfigError::Invalid(format!(
            "{KEY_WEB_CLIENT_SECRET} is set and empty; unset it to run without oml-web, or set the secret oml-web sends (ADR-0070 d2)"
        )));
    }
    let current = web_secret(lookup, KEY_WEB_CLIENT_SECRET, KEY_WEB_CLIENT_SECRET_FILE)?;
    let previous = web_secret(
        lookup,
        KEY_WEB_CLIENT_SECRET_PREVIOUS,
        KEY_WEB_CLIENT_SECRET_PREVIOUS_FILE,
    )?;
    let until = lookup(KEY_WEB_CLIENT_SECRET_PREVIOUS_UNTIL).filter(|v| !v.trim().is_empty());
    let Some(current) = current else {
        return match (previous, until) {
            (None, None) => Ok(WebClient::default()),
            (Some(_), _) => Err(ConfigError::Invalid(format!(
                "{KEY_WEB_CLIENT_SECRET_PREVIOUS} is set and {KEY_WEB_CLIENT_SECRET} is not: a rotation keeps the old secret beside a new one (#230)"
            ))),
            (None, Some(_)) => Err(ConfigError::Invalid(format!(
                "{KEY_WEB_CLIENT_SECRET_PREVIOUS_UNTIL} is set and {KEY_WEB_CLIENT_SECRET_PREVIOUS} is not (#230)"
            ))),
        };
    };
    let client = WebClient::new(Some(current.clone()), None);
    match (previous, until) {
        (None, None) => Ok(client),
        (None, Some(_)) => Err(ConfigError::Invalid(format!(
            "{KEY_WEB_CLIENT_SECRET_PREVIOUS_UNTIL} is set and {KEY_WEB_CLIENT_SECRET_PREVIOUS} is not (#230)"
        ))),
        (Some(_), None) => Err(ConfigError::Invalid(format!(
            "{KEY_WEB_CLIENT_SECRET_PREVIOUS} is set without {KEY_WEB_CLIENT_SECRET_PREVIOUS_UNTIL}, the instant it stops being accepted, at most 7 days ahead (#230)"
        ))),
        (Some(previous), Some(_)) if previous == current => Err(ConfigError::Invalid(format!(
            "{KEY_WEB_CLIENT_SECRET_PREVIOUS} equals {KEY_WEB_CLIENT_SECRET}; a rotation keeps the old secret beside a new one (#230)"
        ))),
        (Some(previous), Some(until)) => {
            // A date, month or year alone names a period, not an instant;
            // each is at most 10 characters (#262).
            let instant = Some(until.trim()).filter(|t| t.len() > 10);
            let until_us = instant.and_then(oml_app::domain::valid_time::parse_now).ok_or_else(|| {
                ConfigError::Invalid(format!(
                    "{KEY_WEB_CLIENT_SECRET_PREVIOUS_UNTIL} {until:?} is not an RFC 3339 instant such as 2026-11-12T09:00:00Z (#230)"
                ))
            })?;
            if until_us > now_us.saturating_add(WEB_CLIENT_ROTATION_MAX_US) {
                return Err(ConfigError::Invalid(format!(
                    "{KEY_WEB_CLIENT_SECRET_PREVIOUS_UNTIL} {until} is more than 7 days after this start; a previous secret is accepted for a bounded window (#230)"
                )));
            }
            Ok(client.with_previous(previous, until_us))
        }
    }
}

/// `OML_` + dotted path in SCREAMING_SNAKE with `__` as the nesting
/// separator — mechanical in both directions (configuration.md).
#[must_use]
pub fn env_name(key: &str) -> String {
    format!("OML_{}", key.to_uppercase().replace('.', "__"))
}

fn file_lookup<'a>(doc: &'a toml::Value, key: &str) -> Option<&'a toml::Value> {
    let mut node = doc;
    for part in key.split('.') {
        node = node.get(part)?;
    }
    Some(node)
}

/// `signup.*` and `quota.*` (ADR-0068 d1): `None` in allowlist mode, the
/// shipped default; in open mode every required value set, and the pages'
/// origin, `oauth.issuer`, set too. A missing or malformed value stops the
/// start, naming the setting.
fn signup_policy(
    lookup: &dyn Fn(&str) -> Option<String>,
    issuer_set: bool,
) -> Result<Option<oml_app::types::SignupPolicy>, ConfigError> {
    use oml_app::domain::signup::{QUOTA_LIMIT_MAX, SignupMode};
    let mode = match lookup(KEY_SIGNUP_MODE) {
        None => SignupMode::Allowlist,
        Some(value) => SignupMode::parse(&value).ok_or_else(|| {
            ConfigError::Invalid(format!(
                "{KEY_SIGNUP_MODE} {value:?} is allowlist or open (ADR-0068 d1)"
            ))
        })?,
    };
    if mode == SignupMode::Allowlist {
        return Ok(None);
    }
    if !issuer_set {
        return Err(ConfigError::Invalid(format!(
            "{KEY_SIGNUP_MODE} is open and {KEY_OAUTH_ISSUER} is not: the pages are served on its origin (ADR-0068 d1)"
        )));
    }
    let required = |key: &str| {
        lookup(key).filter(|v| !v.trim().is_empty()).ok_or_else(|| {
            ConfigError::Invalid(format!(
                "{key} is required when {KEY_SIGNUP_MODE} is open (ADR-0068 d1)"
            ))
        })
    };
    let tenant = required(KEY_SIGNUP_TENANT)?;
    let tenant_id = Uuid::parse_str(tenant.trim()).map_err(|_| {
        ConfigError::Invalid(format!(
            "{KEY_SIGNUP_TENANT} {tenant:?} is not a tenant id (ADR-0068 d1)"
        ))
    })?;
    // Read and ignored for one release: the server issuer adds a sign-up's
    // entry, and doctor names a value still set (ADR-0097 d18).
    let issuer = lookup(KEY_SIGNUP_ISSUER)
        .filter(|v| !v.trim().is_empty())
        .and_then(|v| oml_app::domain::name::Name::parse(v.trim()).ok());
    let number = |key: &str, default: u64| -> Result<u64, ConfigError> {
        match lookup(key) {
            None => Ok(default),
            Some(v) => v
                .trim()
                .parse::<u64>()
                .ok()
                .filter(|n| *n <= QUOTA_LIMIT_MAX)
                .ok_or_else(|| {
                    ConfigError::Invalid(format!(
                        "{key} {v:?} is not a whole number from 0 to {QUOTA_LIMIT_MAX} (ADR-0068 d1)"
                    ))
                }),
        }
    };
    let profiles = quota_profiles(lookup)?;
    let quotas = profiles
        .get(&profiles.signup_profile)
        .expect("quota_profiles declares its signup profile");
    Ok(Some(oml_app::types::SignupPolicy {
        mode,
        tenant_id,
        issuer,
        terms_version: required(KEY_SIGNUP_TERMS_VERSION)?,
        terms_url: required(KEY_SIGNUP_TERMS_URL)?,
        privacy_url: required(KEY_SIGNUP_PRIVACY_URL)?,
        per_ip_per_hour: number(KEY_SIGNUP_PER_IP_PER_HOUR, 5)?,
        quotas,
    }))
}

/// `quota.*` (ADR-0071 d5): `default` from `quota.<quota>`, with ADR-0068's
/// limits and `text_bytes` and `writes_per_month` unlimited until set; each
/// name `quota.profiles` lists, comma-separated, from
/// `quota.profile.<name>.<quota>`, a limit it leaves unset being
/// `default`'s; and `quota.signup_profile`, `default` unless set, which
/// must be declared. A malformed value stops the start, naming the setting.
pub fn quota_profiles(
    lookup: &dyn Fn(&str) -> Option<String>,
) -> Result<oml_app::types::QuotaProfiles, ConfigError> {
    use oml_app::domain::signup::{Quota, Quotas};
    use oml_app::types::DEFAULT_PROFILE;
    let limit = |key: &str, quota: Quota| -> Result<Option<u64>, ConfigError> {
        lookup(key)
            .map(|v| {
                v.trim()
                    .parse::<u64>()
                    .ok()
                    .filter(|n| *n <= quota.max_limit())
                    .ok_or_else(|| {
                        ConfigError::Invalid(format!(
                            "{key} {v:?} is not a whole number from 0 to {} (ADR-0071 d5)",
                            quota.max_limit()
                        ))
                    })
            })
            .transpose()
    };
    let read = |prefix: &str, base: Quotas| -> Result<Quotas, ConfigError> {
        Quota::ALL.into_iter().try_fold(base, |quotas, quota| {
            Ok(
                match limit(&format!("{prefix}.{}", quota.as_str()), quota)? {
                    Some(n) => quotas.with(quota, n),
                    None => quotas,
                },
            )
        })
    };
    let base = read("quota", Quotas::default())?;
    let mut profiles = std::collections::BTreeMap::from([(DEFAULT_PROFILE.to_owned(), base)]);
    for name in lookup(KEY_QUOTA_PROFILES)
        .unwrap_or_default()
        .split(',')
        .map(str::trim)
        .filter(|n| !n.is_empty())
    {
        if oml_app::domain::name::Name::parse(name).is_err() || name == DEFAULT_PROFILE {
            return Err(ConfigError::Invalid(format!(
                "{KEY_QUOTA_PROFILES} names {name:?}: a profile is a name other than {DEFAULT_PROFILE} (ADR-0071 d5)"
            )));
        }
        profiles.insert(
            name.to_owned(),
            read(&format!("quota.profile.{name}"), base)?,
        );
    }
    let signup_profile = lookup(KEY_QUOTA_SIGNUP_PROFILE)
        .map(|v| v.trim().to_owned())
        .unwrap_or_else(|| DEFAULT_PROFILE.to_owned());
    if !profiles.contains_key(&signup_profile) {
        return Err(ConfigError::Invalid(format!(
            "{KEY_QUOTA_SIGNUP_PROFILE} {signup_profile:?} is not a declared profile (ADR-0071 d5)"
        )));
    }
    Ok(oml_app::types::QuotaProfiles {
        profiles,
        signup_profile,
    })
}

impl Config {
    /// Composes defaults, the parsed TOML document and the environment, in
    /// that precedence (configuration.md: defaults < file < environment).
    /// `env` is injected so the precedence law is testable without mutating
    /// the process environment.
    /// `postgres.owner_url` is required, and its absence is refused as
    /// `postgres.role_split` `owner_url_missing`: no single-URL mode exists
    /// (ADR-0034 d4, d5).
    pub fn from_sources(
        file: Option<&str>,
        env: &dyn Fn(&str) -> Option<String>,
    ) -> Result<Self, ConfigError> {
        let doc: Option<toml::Value> = match file {
            None => None,
            Some(text) => Some(text.parse::<toml::Value>().map_err(|e| {
                ConfigError::Invalid(format!("the configuration file is not TOML: {e}"))
            })?),
        };
        let lookup = |key: &str| -> Option<String> {
            if let Some(v) = env(&env_name(key)) {
                return Some(v);
            }
            doc.as_ref()
                .and_then(|d| file_lookup(d, key))
                .and_then(|v| {
                    v.as_str()
                        .map(ToOwned::to_owned)
                        .or_else(|| v.as_integer().map(|n| n.to_string()))
                        .or_else(|| v.as_float().map(|n| n.to_string()))
                        .or_else(|| v.as_bool().map(|b| b.to_string()))
                })
        };
        // The PoC composes the kms-file adapter only (ADR-0023 d4); naming
        // another adapter is refused rather than silently ignored.
        if let Some(adapter) = lookup(KEY_KMS_ADAPTER)
            && adapter != "file"
        {
            return Err(ConfigError::Invalid(format!(
                "kms.adapter {adapter:?} is not available in this composition (kms-file only, ADR-0023 d4)"
            )));
        }
        let postgres_url = lookup(KEY_POSTGRES_URL).ok_or_else(|| {
            ConfigError::Invalid(format!(
                "{KEY_POSTGRES_URL} is required (none — required, configuration.md)"
            ))
        })?;
        let postgres_owner_url = lookup(KEY_POSTGRES_OWNER_URL).ok_or(RoleSplitError {
            reason: RoleSplitReason::OwnerUrlMissing,
        })?;
        let listen = lookup(KEY_LISTEN).unwrap_or_else(|| "127.0.0.1:8080".to_owned());
        let keyring_path =
            lookup(KEY_KEYRING_PATH).map_or_else(|| PathBuf::from("oml-keyring"), PathBuf::from);
        let operator_token_dir = lookup(KEY_OPERATOR_TOKEN_DIR)
            .filter(|v| !v.trim().is_empty())
            .map_or_else(|| PathBuf::from("oml-operator"), PathBuf::from);
        let mail = mail_relay(&lookup)?;
        let previous_journal_key = previous_journal_key(&lookup)?;
        // A value that is not exactly a public origin stops the start
        // (configuration.md, oauth.issuer; ADR-0031 d1).
        let oauth_issuer = lookup(KEY_OAUTH_ISSUER)
            .map(|value| Issuer::parse(&value))
            .transpose()
            .map_err(|e| ConfigError::Invalid(e.to_string()))?;
        // A TOML array in the file, comma-separated in the environment; an
        // entry that does not parse stops the start (configuration.md,
        // server.trusted_proxies; ADR-0042 d7).
        let proxies: Vec<String> = match env(&env_name(KEY_TRUSTED_PROXIES)) {
            Some(list) => list
                .split(',')
                .map(str::trim)
                .filter(|e| !e.is_empty())
                .map(ToOwned::to_owned)
                .collect(),
            None => match doc
                .as_ref()
                .and_then(|d| file_lookup(d, KEY_TRUSTED_PROXIES))
            {
                None => Vec::new(),
                Some(toml::Value::Array(entries)) => entries
                    .iter()
                    .map(|e| {
                        e.as_str().map(ToOwned::to_owned).ok_or_else(|| {
                            ConfigError::Invalid(format!(
                                "{KEY_TRUSTED_PROXIES} entries are strings (configuration.md)"
                            ))
                        })
                    })
                    .collect::<Result<_, _>>()?,
                Some(_) => {
                    return Err(ConfigError::Invalid(format!(
                        "{KEY_TRUSTED_PROXIES} is an array of addresses and CIDR ranges (configuration.md)"
                    )));
                }
            },
        };
        let trusted_proxies = TrustedProxies::parse(&proxies).map_err(ConfigError::Invalid)?;
        // A second listener, never the API's: a value equal to
        // server.listen, or one that is not an address, stops the start
        // (configuration.md, server.metrics_listen; ADR-0042 d11).
        let metrics_listen = match lookup(KEY_METRICS_LISTEN) {
            None => None,
            Some(value) => {
                let addr: std::net::SocketAddr = value.parse().map_err(|_| {
                    ConfigError::Invalid(format!(
                        "{KEY_METRICS_LISTEN} {value:?} is not an address and port (configuration.md)"
                    ))
                })?;
                if value == listen || listen.parse::<std::net::SocketAddr>() == Ok(addr) {
                    return Err(ConfigError::Invalid(format!(
                        "{KEY_METRICS_LISTEN} equals {KEY_LISTEN}: /metrics is never served on the API listener (ADR-0042 d11)"
                    )));
                }
                Some(addr)
            }
        };
        // Only OML's setting turns export on; OTEL_* is never read
        // (configuration.md, server.otlp_endpoint; ADR-0042 d13).
        let otlp_endpoint = lookup(KEY_OTLP_ENDPOINT)
            .map(|value| otlp::Endpoint::parse(&value))
            .transpose()
            .map_err(ConfigError::Invalid)?;
        // A provider is on when both of its values are set; one without the
        // other, or a provider without oauth.issuer, whose origin is the
        // callback's, stops the start (configuration.md web.*; ADR-0045 d17).
        let provider = |id_key: &str,
                        secret_key: &str|
         -> Result<Option<ClientCredentials>, ConfigError> {
            match (lookup(id_key), lookup(secret_key)) {
                (None, None) => Ok(None),
                (Some(client_id), Some(client_secret))
                    if !client_id.is_empty() && !client_secret.is_empty() =>
                {
                    if oauth_issuer.is_none() {
                        return Err(ConfigError::Invalid(format!(
                            "{id_key} is set and {KEY_OAUTH_ISSUER} is not: the sign-in callback is <oauth.issuer>/web/callback/<provider> (ADR-0045 d17)"
                        )));
                    }
                    Ok(Some(ClientCredentials {
                        client_id,
                        client_secret,
                    }))
                }
                _ => Err(ConfigError::Invalid(format!(
                    "{id_key} and {secret_key} are set together or not at all (ADR-0045 d17)"
                ))),
            }
        };
        let web_google = provider(KEY_WEB_GOOGLE_CLIENT_ID, KEY_WEB_GOOGLE_CLIENT_SECRET)?;
        let web_github = provider(KEY_WEB_GITHUB_CLIENT_ID, KEY_WEB_GITHUB_CLIENT_SECRET)?;
        let now_us = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| i64::try_from(d.as_micros()).unwrap_or(i64::MAX));
        let web_client = web_client(&lookup, now_us)?;
        // A brief that serves nothing is no brief: zero and anything but a
        // positive whole number stop the start (ADR-0046 d8).
        let brief_max_tokens = match lookup(KEY_BRIEF_MAX_TOKENS) {
            None => oml_app::domain::brief::BRIEF_MAX_TOKENS_DEFAULT,
            Some(value) => value.parse::<u64>().ok().filter(|n| *n > 0).ok_or_else(|| {
                ConfigError::Invalid(format!(
                    "{KEY_BRIEF_MAX_TOKENS} {value:?} is not a positive whole number of budget tokens (configuration.md)"
                ))
            })?,
        };
        let uploads = upload_settings(&lookup)?;
        let signup = signup_policy(&lookup, oauth_issuer.is_some())?;
        // A hosted server that is not open for sign-up says it is shared
        // here, in the deploy that upgrades past ADR-0076 (d9).
        let shared = match lookup(KEY_SERVER_SHARED).as_deref().map(str::trim) {
            None | Some("false") => false,
            Some("true") => true,
            Some(other) => {
                return Err(ConfigError::Invalid(format!(
                    "{KEY_SERVER_SHARED} {other:?} is not true or false (configuration.md)"
                )));
            }
        };
        let quota_profiles = quota_profiles(&lookup)?;
        // Open sign-up reaches people through a provider's sign-in; with
        // none the pages are off and the policy would silently never apply
        // (ADR-0068 d1).
        if signup.is_some() && web_google.is_none() && web_github.is_none() {
            return Err(ConfigError::Invalid(format!(
                "{KEY_SIGNUP_MODE} is open and neither {KEY_WEB_GOOGLE_CLIENT_ID} nor {KEY_WEB_GITHUB_CLIENT_ID} is set: sign-up needs a provider (ADR-0068 d1)"
            )));
        }
        // A TOML array in the file, comma-separated in the environment; an
        // unknown name, an empty set or a default outside it stops the start
        // (configuration.md search.*; ADR-0049 d4).
        let enabled_names: Option<Vec<String>> = match env(&env_name(KEY_SEARCH_ENABLED)) {
            Some(list) => Some(
                list.split(',')
                    .map(str::trim)
                    .filter(|e| !e.is_empty())
                    .map(ToOwned::to_owned)
                    .collect(),
            ),
            None => match doc.as_ref().and_then(|d| file_lookup(d, KEY_SEARCH_ENABLED)) {
                None => None,
                Some(toml::Value::Array(entries)) => Some(
                    entries
                        .iter()
                        .map(|e| {
                            e.as_str().map(ToOwned::to_owned).ok_or_else(|| {
                                ConfigError::Invalid(format!(
                                    "{KEY_SEARCH_ENABLED} entries are pipeline names (configuration.md)"
                                ))
                            })
                        })
                        .collect::<Result<_, _>>()?,
                ),
                Some(_) => {
                    return Err(ConfigError::Invalid(format!(
                        "{KEY_SEARCH_ENABLED} is an array of pipeline names (configuration.md)"
                    )));
                }
            },
        };
        let enabled = match enabled_names {
            None => DEFAULT_SEARCH_ENABLED.to_vec(),
            Some(names) => SearchConfig::parse_names(&names)
                .map_err(|e| ConfigError::Invalid(e.to_string()))?,
        };
        let default = match lookup(KEY_SEARCH_DEFAULT) {
            None => DEFAULT_SEARCH_PIPELINE,
            Some(name) => Pipeline::parse(name.trim()).ok_or_else(|| {
                ConfigError::Invalid(format!(
                    "{KEY_SEARCH_DEFAULT} {name:?} is not a pipeline this build serves (configuration.md)"
                ))
            })?,
        };
        // The reranking stage: a model this build pins, its directory, and
        // the depth, floor, cap and deadline, each refused naming the key
        // when it does not parse (configuration.md search.rerank.*;
        // ADR-0053 d3-d6).
        let whole = |key: &str, min: u64| -> Result<Option<u64>, ConfigError> {
            lookup(key)
                .map(|v| {
                    v.trim().parse::<u64>().ok().filter(|n| *n >= min).ok_or_else(|| {
                        ConfigError::Invalid(format!(
                            "{key} {v:?} is not a whole number of at least {min} (configuration.md)"
                        ))
                    })
                })
                .transpose()
        };
        let model = match lookup(KEY_RERANK_MODEL) {
            None => oml_rerank::MINILM_L6,
            Some(name) => oml_rerank::model(name.trim()).ok_or_else(|| {
                ConfigError::Invalid(format!(
                    "{KEY_RERANK_MODEL} {name:?} is not a model this build pins (known: {})",
                    oml_rerank::MODELS.map(|m| m.name).join(", ")
                ))
            })?,
        };
        let model_dir = match lookup(KEY_RERANK_MODEL_DIR) {
            None => state_model_dir(env, model.name),
            Some(dir) if PathBuf::from(&dir).is_absolute() => Some(PathBuf::from(dir)),
            Some(dir) => {
                return Err(ConfigError::Invalid(format!(
                    "{KEY_RERANK_MODEL_DIR} {dir:?} is not an absolute path: a relative one would follow the working directory (configuration.md)"
                )));
            }
        };
        let fetch = match lookup(KEY_RERANK_FETCH).as_deref().map(str::trim) {
            None | Some("false") => false,
            Some("true") => true,
            Some(other) => {
                return Err(ConfigError::Invalid(format!(
                    "{KEY_RERANK_FETCH} {other:?} is not true or false (configuration.md)"
                )));
            }
        };
        let depth = whole(KEY_RERANK_DEPTH, 1)?.map_or(oml_app::search::RERANK_DEPTH, |n| {
            usize::try_from(n).unwrap_or(usize::MAX)
        });
        let floor = match lookup(KEY_RERANK_FLOOR).as_deref().map(str::trim) {
            None => oml_app::search::RERANK_FLOOR,
            Some("off") => None,
            Some(v) => Some(v.parse::<f32>().map_err(|_| {
                ConfigError::Invalid(format!(
                    "{KEY_RERANK_FLOOR} {v:?} is not a relevance between 0 and 1, or off (configuration.md)"
                ))
            })?),
        };
        let policy = oml_app::search::RerankPolicy::new(depth, floor)
            .map_err(|e| ConfigError::Invalid(e.to_string()))?;
        let max_concurrent = whole(KEY_RERANK_MAX_CONCURRENT, 1)?
            .map_or(DEFAULT_RERANK_MAX_CONCURRENT, |n| {
                usize::try_from(n).unwrap_or(usize::MAX)
            });
        let timeout_ms = whole(KEY_RERANK_TIMEOUT_MS, 1)?.unwrap_or(DEFAULT_RERANK_TIMEOUT_MS);
        let threads = whole(KEY_RERANK_THREADS, 1)?.map_or(DEFAULT_RERANK_THREADS, |n| {
            usize::try_from(n).unwrap_or(usize::MAX)
        });
        let max_tokens = match whole(KEY_RERANK_MAX_TOKENS, MIN_RERANK_MAX_TOKENS)? {
            None => DEFAULT_RERANK_MAX_TOKENS,
            Some(n) if n <= oml_rerank::MAX_TOKENS as u64 => {
                usize::try_from(n).unwrap_or(oml_rerank::MAX_TOKENS)
            }
            Some(n) => {
                return Err(ConfigError::Invalid(format!(
                    "{KEY_RERANK_MAX_TOKENS} {n} is past the model's {} tokens (configuration.md)",
                    oml_rerank::MAX_TOKENS
                )));
            }
        };
        let rerank = RerankSettings {
            model,
            model_dir,
            fetch,
            limits: oml_rerank::Limits {
                max_concurrent,
                threads,
                max_tokens,
                timeout: std::time::Duration::from_millis(timeout_ms),
            },
        };
        // The learned sparse encoder: its directory, fetch and pool, each
        // refused naming the key when it does not parse (configuration.md
        // search.sparse.*; ADR-0052 d14).
        let sparse = SparseSettings {
            model_dir: match lookup(KEY_SPARSE_MODEL_DIR) {
                None => state_model_dir(env, oml_rerank::DOC_V3_DISTILL.name),
                Some(dir) if PathBuf::from(&dir).is_absolute() => Some(PathBuf::from(dir)),
                Some(dir) => {
                    return Err(ConfigError::Invalid(format!(
                        "{KEY_SPARSE_MODEL_DIR} {dir:?} is not an absolute path: a relative one would follow the working directory (configuration.md)"
                    )));
                }
            },
            fetch: match lookup(KEY_SPARSE_FETCH).as_deref().map(str::trim) {
                None | Some("false") => false,
                Some("true") => true,
                Some(other) => {
                    return Err(ConfigError::Invalid(format!(
                        "{KEY_SPARSE_FETCH} {other:?} is not true or false (configuration.md)"
                    )));
                }
            },
            threads: whole(KEY_SPARSE_THREADS, 1)?.map_or(DEFAULT_SPARSE_THREADS, |n| {
                usize::try_from(n).unwrap_or(usize::MAX)
            }),
        };
        let timings = match lookup(KEY_SEARCH_TIMINGS).as_deref().map(str::trim) {
            None | Some("false") => false,
            Some("true") => true,
            Some(other) => {
                return Err(ConfigError::Invalid(format!(
                    "{KEY_SEARCH_TIMINGS} {other:?} is not true or false (configuration.md)"
                )));
            }
        };
        // A cap of zero would count nothing: zero and anything but a
        // positive whole number stop the start (ADR-0092 d6).
        let catalog_count_cap = match lookup(KEY_CATALOG_COUNT_CAP) {
            None => oml_app::search::CATALOG_COUNT_CAP_DEFAULT,
            Some(value) => value.trim().parse::<u64>().ok().filter(|n| *n > 0).ok_or_else(|| {
                ConfigError::Invalid(format!(
                    "{KEY_CATALOG_COUNT_CAP} {value:?} is not a positive whole number (configuration.md)"
                ))
            })?,
        };
        let search = SearchConfig::new(&enabled, default)
            .map_err(|e| ConfigError::Invalid(e.to_string()))?
            .with_rerank(policy)
            .with_timings(timings)
            .with_catalog_count_cap(catalog_count_cap);
        Ok(Self {
            postgres_url,
            postgres_owner_url,
            listen,
            keyring_path,
            oauth_issuer,
            trusted_proxies,
            metrics_listen,
            otlp_endpoint,
            shared,
            web_google,
            web_github,
            web_client,
            brief_max_tokens,
            signup,
            quota_profiles,
            search,
            rerank,
            sparse,
            uploads,
            operator_token_dir,
            previous_journal_key,
            mail,
        })
    }

    /// The web pages over the configured providers, or `None` when no
    /// provider is set and the pages are off (ADR-0045 d1, d17).
    #[must_use]
    pub fn web_pages(&self) -> Option<WebPages> {
        let mut providers = Vec::new();
        if let Some(google) = &self.web_google {
            providers.push((Provider::Google, google.client_id.clone()));
        }
        if let Some(github) = &self.web_github {
            providers.push((Provider::GitHub, github.client_id.clone()));
        }
        (!providers.is_empty()).then(|| {
            #[cfg(feature = "e2e-sign-in")]
            if let Some(email) = std::env::var(e2e::EMAIL_VAR)
                .ok()
                .filter(|e| !e.trim().is_empty())
            {
                eprintln!(
                    "oml-server-lead: WARNING: built with e2e-sign-in and {} set: every GitHub sign-in admits {email} without calling GitHub; never serve people with this build",
                    e2e::EMAIL_VAR
                );
                let pages = WebPages::new(providers, e2e::E2eSignIn { email });
                return match &self.signup {
                    Some(policy) => pages.with_signup(policy.clone()),
                    None => pages,
                };
            }
            let pages = WebPages::new(
                providers,
                ProviderClients {
                    google: self.web_google.clone(),
                    github: self.web_github.clone(),
                },
            );
            match &self.signup {
                Some(policy) => pages.with_signup(policy.clone()),
                None => pages,
            }
        })
    }

    /// Reads `--config <path>` (when given) and the process environment.
    pub fn load(
        config_path: Option<&Path>,
        env: &dyn Fn(&str) -> Option<String>,
    ) -> Result<Self, ConfigError> {
        let file = match config_path {
            None => None,
            Some(path) => Some(std::fs::read_to_string(path).map_err(|e| {
                ConfigError::Invalid(format!("cannot read {}: {e}", path.display()))
            })?),
        };
        Self::from_sources(file.as_deref(), env)
    }
}

// ---------------------------------------------------------------------------
// The role-split boot (ADR-0034 d4, d5)
// ---------------------------------------------------------------------------

/// Why the role-split boot did not finish: a `postgres.role_split`
/// refusal, by reason or as a catalog read that failed (ADR-0034 d5), or a
/// connection or migration that failed.
#[derive(Debug, thiserror::Error)]
pub enum SplitBootError {
    #[error(transparent)]
    RoleSplit(#[from] RoleSplitCheckError),
    #[error("postgres owner connect: {0}")]
    OwnerConnect(sqlx::Error),
    #[error("migrate on boot: {0}")]
    Migrate(#[from] sqlx::migrate::MigrateError),
    #[error("postgres login: {0}")]
    Login(sqlx::Error),
}

/// The two logins the boot migrated and serves under, as each URL's
/// `current_user` reads them (ADR-0034 d2: no role name is configured).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SplitRoles {
    pub owner: String,
    pub serving: String,
}

/// The lead's boot before its keyring (ADR-0034 d4): over `store`'s
/// serving pool and an owner pool opened at `owner_url` with
/// `oml.serving_role` set, d5's checks before migrating, the migrations on
/// the owner pool, d5's checks after, then the owner pool closed on every
/// path, a refusal's included, so no owner connection outlives the boot
/// but d11's partition DDL (d8). The caller binds no listener unless this
/// returns `Ok`.
pub async fn split_boot(store: &PgStore, owner_url: &str) -> Result<SplitRoles, SplitBootError> {
    let owner = store
        .connect_owner(owner_url)
        .await
        .map_err(SplitBootError::OwnerConnect)?;
    let booted = split_boot_on(store, &owner).await;
    owner.close().await;
    booted
}

async fn split_boot_on(store: &PgStore, owner: &PgPool) -> Result<SplitRoles, SplitBootError> {
    role_split_preflight(owner, store.pool()).await?;
    let aligned = store.migrate_as(owner).await?;
    if aligned > 0 {
        tracing::info!(
            aligned,
            "stored the status v0.5.1 served on workspaces whose column disagreed, before 0017"
        );
    }
    role_split_postflight(owner, store.pool()).await?;
    Ok(SplitRoles {
        owner: current_user(owner).await?,
        serving: current_user(store.pool()).await?,
    })
}

async fn current_user(pool: &PgPool) -> Result<String, SplitBootError> {
    sqlx::query_scalar("SELECT current_user::text")
        .fetch_one(pool)
        .await
        .map_err(SplitBootError::Login)
}

// ---------------------------------------------------------------------------
// kms-file keyring (ADR-0023 d4: a 0600 file, refused when looser)
// ---------------------------------------------------------------------------

/// The deployment signing key in a 0600 hex file, created on first start.
#[derive(Debug, Clone)]
pub struct FileKeyring {
    path: PathBuf,
}

impl FileKeyring {
    #[must_use]
    pub fn new(path: PathBuf) -> Self {
        Self { path }
    }

    fn read(&self) -> Result<SigningKey, KeyringError> {
        let meta = std::fs::metadata(&self.path).map_err(|e| KeyringError::Io(e.to_string()))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = meta.permissions().mode();
            if mode & 0o077 != 0 {
                return Err(KeyringError::Permissions(format!(
                    "{} has mode {:o}",
                    self.path.display(),
                    mode & 0o777
                )));
            }
        }
        #[cfg(not(unix))]
        let _ = &meta;
        let text =
            std::fs::read_to_string(&self.path).map_err(|e| KeyringError::Io(e.to_string()))?;
        let raw = hex_decode32(text.trim())
            .ok_or_else(|| KeyringError::Corrupt("not 64 hex characters".to_owned()))?;
        Ok(SigningKey::from_bytes(&raw))
    }

    fn create(&self) -> Result<SigningKey, KeyringError> {
        if let Some(parent) = self.path.parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent).map_err(|e| KeyringError::Io(e.to_string()))?;
        }
        let mut seed = [0_u8; 32];
        getrandom::getrandom(&mut seed).map_err(|e| KeyringError::Io(e.to_string()))?;
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            options.mode(0o600);
        }
        match options.open(&self.path) {
            Ok(mut file) => {
                use std::io::Write as _;
                let mut text = hex_encode(&seed);
                text.push('\n');
                file.write_all(text.as_bytes())
                    .map_err(|e| KeyringError::Io(e.to_string()))?;
                Ok(SigningKey::from_bytes(&seed))
            }
            // A concurrent first start won the create; read what it minted.
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => self.read(),
            Err(e) => Err(KeyringError::Io(e.to_string())),
        }
    }
}

impl KeyringStore for FileKeyring {
    async fn load_or_create(&self) -> Result<SigningKey, KeyringError> {
        if self.path.exists() {
            self.read()
        } else {
            self.create()
        }
    }
}

fn hex_encode(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        out.push_str(&format!("{b:02x}"));
    }
    out
}

/// `journal.previous_public_key` (64 hex characters) and
/// `journal.previous_key_cross_sig` (128): a value that does not parse
/// stops the start naming the setting, and a cross-signature without its
/// key is refused, so neither is ever read as unset (ADR-0002, the
/// amendment of 2026-12-03, d7c).
fn previous_journal_key(
    lookup: &impl Fn(&str) -> Option<String>,
) -> Result<Option<oml_app::app::PreviousJournalKey>, ConfigError> {
    let set = |key: &str| lookup(key).filter(|v| !v.trim().is_empty());
    let cross_sig = set(KEY_JOURNAL_PREVIOUS_KEY_CROSS_SIG)
        .map(|v| {
            hex_decode(v.trim())
                .and_then(|b| Signature::from_slice(&b).ok())
                .ok_or_else(|| {
                    ConfigError::Invalid(format!(
                        "{KEY_JOURNAL_PREVIOUS_KEY_CROSS_SIG} is not 128 hex characters"
                    ))
                })
        })
        .transpose()?;
    let Some(public) = set(KEY_JOURNAL_PREVIOUS_PUBLIC_KEY) else {
        return match cross_sig {
            None => Ok(None),
            Some(_) => Err(ConfigError::Invalid(format!(
                "{KEY_JOURNAL_PREVIOUS_KEY_CROSS_SIG} is set without {KEY_JOURNAL_PREVIOUS_PUBLIC_KEY}"
            ))),
        };
    };
    let public_key = hex_decode32(public.trim())
        .and_then(|b| VerifyingKey::from_bytes(&b).ok())
        .ok_or_else(|| {
            ConfigError::Invalid(format!(
                "{KEY_JOURNAL_PREVIOUS_PUBLIC_KEY} is not an ed25519 public key in 64 hex characters"
            ))
        })?;
    Ok(Some(oml_app::app::PreviousJournalKey {
        public_key,
        cross_sig,
    }))
}

fn hex_decode(s: &str) -> Option<Vec<u8>> {
    if !s.len().is_multiple_of(2) {
        return None;
    }
    s.as_bytes()
        .chunks(2)
        .map(|c| {
            let hi = (c[0] as char).to_digit(16)?;
            let lo = (c[1] as char).to_digit(16)?;
            u8::try_from(hi * 16 + lo).ok()
        })
        .collect()
}

fn hex_decode32(s: &str) -> Option<[u8; 32]> {
    if s.len() != 64 {
        return None;
    }
    let mut out = [0_u8; 32];
    for (i, chunk) in s.as_bytes().chunks(2).enumerate() {
        let hi = (chunk[0] as char).to_digit(16)?;
        let lo = (chunk[1] as char).to_digit(16)?;
        out[i] = u8::try_from(hi * 16 + lo).ok()?;
    }
    Some(out)
}

// ---------------------------------------------------------------------------
// Runtime port adapters
// ---------------------------------------------------------------------------

/// The signer port over the keyring-loaded deployment key — composed by the
/// lead only (ADR-0023 d13; workspace-plan.md ninth trait).
pub struct LeadSigner(SigningKey);

impl LeadSigner {
    #[must_use]
    pub fn new(key: SigningKey) -> Self {
        Self(key)
    }

    /// The raw 32-byte ed25519 public key as 64 hex characters — public
    /// material an operator hands to verifiers out of band (chain-format.md
    /// "How the public key reaches an export recipient"; no API endpoint
    /// serves it in the PoC).
    #[must_use]
    pub fn public_key_hex(&self) -> String {
        hex_encode(&self.0.verifying_key().to_bytes())
    }
}

impl Signer for LeadSigner {
    fn sign(&self, signed_bytes: &[u8]) -> Signature {
        self.0.sign(signed_bytes)
    }

    fn verifying_key(&self) -> VerifyingKey {
        self.0.verifying_key()
    }
}

/// Wall-clock time as the fixed-width signed form (chain-format.md).
pub struct SystemClock;

impl Clock for SystemClock {
    fn now(&self) -> EventTime {
        system_event_time()
    }
}

/// OS-randomness identity: uuids and 256-bit key material.
pub struct OsIds;

impl IdGen for OsIds {
    fn new_id(&self) -> Uuid {
        let mut bytes = [0_u8; 16];
        getrandom::getrandom(&mut bytes).expect("the OS random source is available");
        uuid::Builder::from_random_bytes(bytes).into_uuid()
    }

    fn new_secret(&self) -> [u8; 32] {
        let mut bytes = [0_u8; 32];
        getrandom::getrandom(&mut bytes).expect("the OS random source is available");
        bytes
    }
}

/// The lead's rule set, one per process: every app the lead composes scans
/// with it, and the metrics listener reads its counts (ADR-0065 d11). The
/// personal-data rules stay off (d6).
static RULES: std::sync::LazyLock<oml_scan::RuleSet> =
    std::sync::LazyLock::new(|| oml_scan::RuleSet::new(oml_scan::Options::default()));

/// The deterministic scanner the lead composes: the compiled `oml-scan/1.3`
/// rule set (ADR-0065), rules, not a model — same input, same verdict
/// (admission.md). A submission's body is reported as `/body`; an anchor
/// value as `/anchor`, its field named by the refusal itself (ADR-0057 d2).
/// The PoC's `[oml:veto]` and `[oml:hold]` markers stay as rules (d10).
pub struct RuleScanner;

/// Above this many bytes a scan leaves the async worker: a mebibyte takes
/// about 13 ms in a release build, and a worker held that long stalls every
/// request queued on it (ADR-0065 d9).
pub const BLOCKING_SCAN_BYTES: usize = 64 * 1024;

/// Run a scan of `len` bytes, off the async worker when it is long and the
/// runtime has other workers to carry the rest (`block_in_place` on a
/// multi-thread runtime); in place otherwise.
fn off_the_executor<T>(len: usize, scan: impl FnOnce() -> T) -> T {
    let multi = tokio::runtime::Handle::try_current()
        .is_ok_and(|h| h.runtime_flavor() == tokio::runtime::RuntimeFlavor::MultiThread);
    if len > BLOCKING_SCAN_BYTES && multi {
        tokio::task::block_in_place(scan)
    } else {
        scan()
    }
}

fn scanned_field(envelope: &AdmissionEnvelope<'_>) -> &'static str {
    match envelope.kind {
        "anchor" => "/anchor",
        "claim_key" => "/claim_key",
        "reason" => "/reason",
        _ => "/body",
    }
}

impl Scanner for RuleScanner {
    fn scan(&self, envelope: &AdmissionEnvelope<'_>) -> ScanOutcome {
        let field = scanned_field(envelope);
        let verdict = off_the_executor(envelope.body.len(), || {
            RULES.scan(&[(field, envelope.body)])
        });
        match (&verdict, verdict.reason()) {
            (oml_scan::Verdict::Veto(_), Some(reason)) => ScanOutcome::Veto(reason),
            (oml_scan::Verdict::Hold(_), Some(reason)) => ScanOutcome::Hold(reason),
            _ => ScanOutcome::Pass,
        }
    }

    fn version(&self) -> Option<&'static str> {
        Some(oml_scan::RULESET)
    }

    fn findings(&self, envelope: &AdmissionEnvelope<'_>) -> Vec<oml_app::ports::ScanFinding> {
        off_the_executor(envelope.body.len(), || {
            RULES.findings(scanned_field(envelope), envelope.body)
        })
        .iter()
        .map(port_finding)
        .collect()
    }

    /// One scan, counted once: the verdict and every finding behind it,
    /// the holds of a held version or the vetoes of a refused one
    /// (ADR-0074 d23).
    fn assess(
        &self,
        envelope: &AdmissionEnvelope<'_>,
    ) -> (ScanOutcome, Vec<oml_app::ports::ScanFinding>) {
        let field = scanned_field(envelope);
        let verdict = off_the_executor(envelope.body.len(), || {
            RULES.scan(&[(field, envelope.body)])
        });
        let outcome = match (&verdict, verdict.reason()) {
            (oml_scan::Verdict::Veto(_), Some(reason)) => ScanOutcome::Veto(reason),
            (oml_scan::Verdict::Hold(_), Some(reason)) => ScanOutcome::Hold(reason),
            _ => ScanOutcome::Pass,
        };
        let found = match &verdict {
            oml_scan::Verdict::Pass => Vec::new(),
            oml_scan::Verdict::Hold(f) | oml_scan::Verdict::Veto(f) => {
                f.iter().map(port_finding).collect()
            }
        };
        (outcome, found)
    }

    fn info(&self) -> Option<oml_app::ports::ScannerInfo> {
        Some(oml_app::ports::ScannerInfo {
            version: oml_scan::RULESET,
            rules: RULES.rules(),
            pii: RULES.options().pii,
        })
    }
}

/// A rule-set finding as the scanner port carries it: its place in the
/// scanned text, never the text (ADR-0065 d8; ADR-0074 d23).
fn port_finding(f: &oml_scan::Finding) -> oml_app::ports::ScanFinding {
    oml_app::ports::ScanFinding {
        class: f.class.to_owned(),
        rule: f.rule.to_owned(),
        veto: f.action == oml_scan::Action::Veto,
        at: f.location(),
        place: Some(oml_app::ports::FindingPlace {
            line: u32::try_from(f.line).unwrap_or(u32::MAX),
            via: f.via.to_owned(),
            span: (f.span.0 as u64, f.span.1 as u64),
        }),
    }
}

/// The findings the lead's scanner counted since start, by class, rule and
/// action: what `oml_scan_findings_total` serves (ADR-0065 d11). Counts
/// only; no finding carries what it matched.
#[must_use]
pub fn scan_counts() -> Vec<(&'static str, &'static str, &'static str, u64)> {
    RULES
        .counts()
        .into_iter()
        .map(|(class, rule, action, n)| (class, rule, action.as_str(), n))
        .collect()
}

// ---------------------------------------------------------------------------
// Startup: tenant enumeration, fork check, enrollment token
// ---------------------------------------------------------------------------

/// What the start's read of each tenant's default search pipeline found
/// (ADR-0049 d15): the tenants whose default the lead does not serve, with
/// that name, and the tenants whose default could not be read, with the
/// failure. The read only warns, so a failure is named, never fatal.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TenantDefaultScan {
    pub unserved: Vec<(Uuid, String)>,
    pub unread: Vec<(Uuid, String)>,
}

/// Reads each of `tenants`' journalled default search pipeline, in order,
/// and sorts out the ones `search` does not serve and the ones whose read
/// failed: what the start warns about (ADR-0049 d15).
pub async fn unserved_tenant_defaults(
    store: &PgStore,
    tenants: &[Uuid],
    search: &SearchConfig,
) -> TenantDefaultScan {
    let mut scan = TenantDefaultScan::default();
    for &tenant in tenants {
        match oml_app::ports::JournalStore::tenant_search_default(store, tenant).await {
            Ok(Some(name)) if !Pipeline::parse(&name).is_some_and(|p| search.serves(p)) => {
                scan.unserved.push((tenant, name));
            }
            Ok(_) => {}
            Err(e) => scan.unread.push((tenant, e.to_string())),
        }
    }
    scan
}

/// Every tenant id, under the 0003 startup-enumeration policy (the ordinary
/// RLS context names one tenant; the startup sweep must see them all).
pub async fn enumerate_tenants(pool: &PgPool) -> Result<Vec<Uuid>, sqlx::Error> {
    let mut tx = pool.begin().await?;
    sqlx::query("SELECT set_config('oml.startup_check', 'on', true)")
        .execute(&mut *tx)
        .await?;
    let rows = sqlx::query("SELECT id FROM tenants ORDER BY id")
        .fetch_all(&mut *tx)
        .await?;
    tx.commit().await?;
    rows.iter()
        .map(|r| r.try_get("id"))
        .collect::<Result<_, _>>()
}

/// The start log's event for a changed journal key the start journalled no
/// rotation for (ADR-0002, the amendment of 2026-12-03, d7d).
pub const EVENT_JOURNAL_KEY_CHANGED: &str = "journal_key_changed";

/// At the lead's start, each tenant's chain under `signing_key` (ADR-0002,
/// the amendment of 2026-12-03, d7b to d7d): a head an earlier key signed
/// gets `system.signing_key_rotated` from `previous`; the first chain that
/// cannot is the refusal, with every such tenant named in the detail. A
/// chain the store could not read is `previous_key_mismatch`'s kin and
/// named so: nothing is journalled on it.
///
/// # Errors
/// The refusal and its detail.
pub async fn journal_key_at_start(
    store: &PgStore,
    signing_key: &SigningKey,
    tenants: &[Uuid],
    previous: Option<oml_app::app::PreviousJournalKey>,
) -> Result<(), (oml_app::app::JournalKeyRefusal, String)> {
    journal_key_at_start_counted(store, signing_key, tenants, previous, None)
        .await
        .0
}

/// [`journal_key_at_start`], with what the start found of each chain for
/// the journal-key status route (ADR-0002 d7i). A chain whose head the
/// previous key signed is verified from its checkpoint under that key
/// before its rotation is sealed (d7g, d7j), so a start after a pre-flight
/// reads only what was written since. A break that check finds writes the
/// tenant's chain-unverified marker under `markers`, the server's
/// `operator.token_dir` (ADR-0002, the note of 2026-12-08, J6).
pub async fn journal_key_at_start_counted(
    store: &PgStore,
    signing_key: &SigningKey,
    tenants: &[Uuid],
    previous: Option<oml_app::app::PreviousJournalKey>,
    markers: Option<&std::path::Path>,
) -> (
    Result<(), (oml_app::app::JournalKeyRefusal, String)>,
    journal_verify::KeyChains,
) {
    let app = lead_app(store, signing_key.clone());
    let mut chains = journal_verify::KeyChains::default();
    let mut refused: Option<oml_app::app::JournalKeyRefusal> = None;
    let mut details = Vec::new();
    // d7g's rows wait until the start's refusal is known: a refused start
    // writes none (B5 as the note of 2026-12-08, J4, amends it).
    let mut pending = Vec::new();
    for tenant_id in tenants {
        let verified = previous_chain_verified(
            store,
            signing_key,
            *tenant_id,
            previous,
            &mut pending,
            markers,
        )
        .await;
        let outcome = match verified {
            Err(refusal) => Ok(Err(refusal)),
            Ok(verified) => {
                app.journal_key_at_start_verified(*tenant_id, previous.as_ref(), verified)
                    .await
            }
        };
        match outcome {
            Ok(Ok(oml_app::app::JournalKeyOutcome::Rotated)) => {
                chains.rotated_at_start += 1;
                tracing::warn!(
                    event = "journal_key_rotated",
                    tenant = %tenant_id,
                    "the journal key changed: system.signing_key_rotated journalled, cross-signed by the previous key"
                );
            }
            Ok(Ok(oml_app::app::JournalKeyOutcome::Current)) => chains.current += 1,
            Ok(Err(refusal)) => {
                chains.refused += 1;
                refused.get_or_insert(refusal);
                details.push(format!("tenant {tenant_id}: {}", refusal.as_str()));
            }
            Err(e) => {
                chains.refused += 1;
                refused.get_or_insert(oml_app::app::JournalKeyRefusal::PreviousKeyMismatch);
                details.push(format!("tenant {tenant_id}: chain head unread: {e}"));
            }
        }
    }
    if refused.is_none() {
        let writer = journal_verify::ChainVerifier::new(store, signing_key, None);
        for (row, replace) in &pending {
            writer.write(row, *replace).await;
        }
    }
    let result = match refused {
        None => Ok(()),
        Some(refusal) => Err((refusal, details.join("; "))),
    };
    (result, chains)
}

/// d7g's check before a rotation, from the tenant's checkpoint (d7j): where
/// the head is the previous key's and its cross-signature names the lead's
/// key, the chain verified under the previous key and the rotations in it,
/// its head the answer; `None` where no rotation is due or the check could
/// not read the chain, which the app's start then reads whole; and
/// `previous_chain_unverified` where it found an event that does not
/// verify, which deletes the checkpoint above it. The row a passing check
/// would write is pushed to `pending`, written once the start is known not
/// to be refused (J4).
async fn previous_chain_verified(
    store: &PgStore,
    signing_key: &SigningKey,
    tenant_id: Uuid,
    previous: Option<oml_app::app::PreviousJournalKey>,
    pending: &mut Vec<(oml_pg::JournalCheckpoint, bool)>,
    markers: Option<&std::path::Path>,
) -> Result<Option<oml_app::domain::ChainHead>, oml_app::app::JournalKeyRefusal> {
    use oml_app::ed25519_dalek::Verifier as _;
    use oml_app::ports::JournalStore as _;
    let Some(previous) = previous else {
        return Ok(None);
    };
    let Ok(Some(head)) = store.chain_head(tenant_id).await else {
        return Ok(None);
    };
    let Ok(page) = store.events_range(tenant_id, head.seq, 1).await else {
        return Ok(None);
    };
    let Some(event) = page.into_iter().find(|e| e.envelope.seq == head.seq) else {
        return Ok(None);
    };
    let lead = signing_key.verifying_key();
    let cross_signed = previous.cross_sig.is_some_and(|sig| {
        oml_app::domain::verify_rotation_cross_sig(&previous.public_key, &lead, &sig).is_ok()
    });
    if lead.verify(&event.signed_bytes, &event.sig).is_ok()
        || previous
            .public_key
            .verify(&event.signed_bytes, &event.sig)
            .is_err()
        || !cross_signed
    {
        return Ok(None);
    }
    let verifier =
        journal_verify::ChainVerifier::new(store, signing_key, Some(previous.public_key))
            .deferring()
            .markers(markers);
    let check = verifier
        .check_tenant(
            tenant_id,
            &KeySet::new(vec![previous.public_key]),
            false,
            None,
        )
        .await;
    match check.result {
        Ok(verified) => {
            pending.extend(check.pending);
            Ok(Some(verified))
        }
        Err(journal_verify::ChainFailure::Unread(_)) => Ok(None),
        Err(_) => Err(oml_app::app::JournalKeyRefusal::PreviousChainUnverified),
    }
}

/// The ADR-0002 d7 startup fork check: every stored chain verifies against
/// its stored head under the deployment key, or the lead refuses writes.
pub async fn startup_fork_check(
    store: &PgStore,
    verifying_key: VerifyingKey,
    tenants: &[Uuid],
) -> Result<(), String> {
    startup_journal_checks(store, verifying_key, tenants)
        .await
        .0
}

/// The startup former-names check (ADR-0091 d4), as [`startup_journal_checks`]
/// runs it beside the fork check.
pub async fn startup_former_names_check(
    store: &PgStore,
    verifying_key: VerifyingKey,
    tenants: &[Uuid],
) -> Result<(), String> {
    startup_journal_checks(store, verifying_key, tenants)
        .await
        .1
}

/// The most former names the start names one by one; past it the failure
/// gives their count.
pub const FORMER_NAMES_LISTED: usize = 20;

/// The journal checks of the lead's start, in one read of every stored
/// event: the ADR-0002 d7 fork check, then the former-names check of
/// ADR-0091 d4, which reads each event the fork check pages through the
/// former-name map. The second fails naming `journal_unmapped_former_name`,
/// how many former names the map does not cover, and the first
/// [`FORMER_NAMES_LISTED`] by tenant, seq, event type and name; a lead that
/// fails it is not ready (`/readyz` reports `former_names`), and every
/// reader that meets such an event fails closed naming it. A chain the fork
/// check could not read fails both.
pub async fn startup_journal_checks(
    store: &PgStore,
    verifying_key: VerifyingKey,
    tenants: &[Uuid],
) -> (Result<(), String>, Result<(), String>) {
    let keys = KeySet::new(vec![verifying_key]);
    let mut failures = Vec::new();
    let mut found: Vec<String> = Vec::new();
    let mut count = 0_usize;
    let mut unread = Vec::new();
    for tenant_id in tenants {
        let verified = store
            .verify_stored_chain_reading(*tenant_id, &keys, |event| {
                let envelope = &event.envelope;
                for name in oml_app::domain::former_names::unmapped_former_names(
                    &envelope.event_type,
                    &envelope.payload,
                ) {
                    count += 1;
                    if found.len() < FORMER_NAMES_LISTED {
                        found.push(format!(
                            "tenant {tenant_id} seq {} {} names {name:?}",
                            envelope.seq, envelope.event_type
                        ));
                    }
                }
            })
            .await;
        match verified {
            Ok(_) => {}
            Err(ForkCheckError::EmptyChain) => {
                failures.push(format!("tenant {tenant_id}: tenants row with no chain"));
            }
            Err(ForkCheckError::Store(e)) => {
                unread.push(format!("tenant {tenant_id}: {e}"));
                failures.push(format!("tenant {tenant_id}: {e}"));
            }
            Err(e) => failures.push(format!("tenant {tenant_id}: {e}")),
        }
    }
    let fork = if failures.is_empty() {
        Ok(())
    } else {
        Err(failures.join("; "))
    };
    let former = if !unread.is_empty() {
        Err(format!(
            "journal_unmapped_former_name: the journal could not be read ({})",
            unread.join("; ")
        ))
    } else if count == 0 {
        Ok(())
    } else {
        let more = count.saturating_sub(found.len());
        Err(format!(
            "journal_unmapped_former_name: {count} former names the former-name map does not cover ({}{}) (ADR-0091 d4)",
            found.join("; "),
            if more > 0 {
                format!("; and {more} more")
            } else {
                String::new()
            }
        ))
    };
    (fork, former)
}

/// The startup names check: the store holds no row that predates names, or
/// the failure names `names_assigned` and each table that holds one. The
/// lead's start runs it after its naming, and alone when the fork check
/// failed, since the naming signs ([`start_lead`]); a lead that fails it
/// serves no request (`/readyz` reports `names_assigned`, every other route
/// answers `system.unavailable`) rather than failing request by request on
/// the first row with no name (ADR-0026 d11). A store this build
/// bootstrapped passes, and a store the check cannot read fails it.
pub async fn startup_names_check(store: &PgStore, tenants: &[Uuid]) -> Result<(), String> {
    match store.rows_without_names(tenants).await {
        Ok(rows) if rows.is_empty() => Ok(()),
        Ok(rows) => {
            let rows: Vec<String> = rows
                .iter()
                .map(|(table, n)| format!("{table} {n}"))
                .collect();
            Err(format!(
                "names_assigned: rows that predate names ({}), which the lead names at its \
                 start, before it serves (ADR-0026 d11)",
                rows.join(", ")
            ))
        }
        Err(e) => Err(format!("names_assigned: the store could not be read: {e}")),
    }
}

/// The lead's naming at its start, before it serves: every row of
/// `tenants` that predates names is named under rules 1–5 of http-api.md
/// "Rows created before names", in one `system.names_assigned` per chain
/// that has any, and then the startup names check reads that none is left,
/// so a chain the naming refuses, or a row it leaves, fails the start's
/// names by name. A chain with nothing to name journals nothing, so every
/// later start journals nothing (ADR-0026 d11, d15).
async fn startup_names(
    app: &LeadApp,
    store: &PgStore,
    tenants: &[Uuid],
) -> Result<Vec<AssignedNames>, String> {
    let assigned = app
        .name_rows_that_predate_names(tenants)
        .await
        .map_err(|e| format!("names_assigned: {e}"))?;
    startup_names_check(store, tenants).await?;
    // The upgrade window: every service admin key is converted to a
    // maintenance key, every other admin key with no accepted link and no
    // link pending is suspended, one suspended so past thirty days
    // revoked, and every open investigation of a key that counts as no
    // person closed, before the lead serves (ADR-0097 d16, d21, the
    // production migration; D27 of 2026-11-28; #537).
    let sweep = app
        .suspend_unlinked_admin_keys(tenants)
        .await
        .map_err(|e| format!("admin.key_unlinked_suspended: {e}"))?;
    if sweep.converted > 0 {
        eprintln!(
            "oml-server: {} service admin keys converted to maintenance keys at start (ADR-0097 d18)",
            sweep.converted
        );
    }
    // Today is a day the server ran (ADR-0097 d19; answer 35 of
    // 2026-12-03).
    app.record_heartbeat()
        .await
        .map_err(|e| format!("auth.heartbeat: {e}"))?;
    // The root-reach row: grants in another person's root wait on a
    // pending act, and connections from admin-minted codes there end
    // (ADR-0097, the production migration; amendment of 2026-12-03,
    // answer 34).
    let reach = app
        .pend_root_reach(tenants)
        .await
        .map_err(|e| format!("admin.root_reach_upgrade: {e}"))?;
    if reach.grants_pended + reach.connections_revoked > 0 {
        eprintln!(
            "oml-server: {} keys' grants in another person's root wait on a second admin person, \
             and {} connections from admin-minted connect codes were revoked, at start (ADR-0097)",
            reach.grants_pended, reach.connections_revoked
        );
    }
    if sweep.investigations_closed > 0 {
        eprintln!(
            "oml-server: {} open investigations closed at start, their keys counting as no person \
             (ADR-0097 d16)",
            sweep.investigations_closed
        );
    }
    if sweep.suspended + sweep.revoked > 0 {
        eprintln!(
            "oml-server: {} unlinked admin keys suspended and {} revoked at start \
             (ADR-0097 d21); each links itself with `oml keys link-self --person <name> --reason <why>`",
            sweep.suspended, sweep.revoked
        );
    }
    Ok(assigned)
}

/// The single-use enrollment token minted against an empty database
/// (deployment.md bootstrap; the PoC lead prints it to stdout).
#[must_use]
pub fn mint_enrollment_token() -> String {
    let mut bytes = [0_u8; 24];
    getrandom::getrandom(&mut bytes).expect("the OS random source is available");
    format!("enr_{}", hex_encode(&bytes))
}

// ---------------------------------------------------------------------------
// The connections' operational removal
// ---------------------------------------------------------------------------

/// How often [`spawn_connection_sweep`] runs [`sweep_connections`]: an hour,
/// so a registration that never connected is gone at most an hour past its
/// 24 hours, and a lapsed row at most an hour past its expiry (ADR-0031 d5,
/// d9, d10).
pub const CONNECTION_SWEEP_SECONDS: u64 = 60 * 60;

/// What one [`sweep_connections`] removed, summed over the tenants it saw.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ConnectionSweep {
    /// The tenants the sweep enumerated and swept.
    pub tenants: usize,
    /// Registrations that had not connected 24 hours after they registered.
    pub registrations_removed: u64,
    /// `authorized` connections whose authorization code lapsed unexchanged.
    pub connections_removed: u64,
    /// Token rows past their own expiry, or of a revoked connection.
    pub tokens_removed: u64,
    /// Revoked connections whose `auth_code_hash` was cleared.
    pub codes_cleared: u64,
    /// Authorization requests 24 hours past their expiry.
    pub authorizations_removed: u64,
    /// Web sessions past their expiry (ADR-0045 d5).
    pub web_sessions_removed: u64,
}

/// The operational removal at `at` (postgres-schema.md, connections): every
/// registration that has not connected and registered 24 hours or more
/// before `at`, then, for every tenant the store holds now, the store's
/// [`sweep_expired`](oml_app::ports::ConnectionStore::sweep_expired). It
/// journals nothing (ADR-0031 d5, d9, d10, d12). A failed enumeration or
/// removal fails the whole sweep with its reason; what an earlier step
/// removed stays removed, and the next sweep repeats the rest.
pub async fn sweep_connections(store: &PgStore, at: &EventTime) -> Result<ConnectionSweep, String> {
    use oml_app::domain::oauth::UNUSED_REGISTRATION_SECONDS;
    use oml_app::ports::ConnectionStore as _;

    let registered_by = EventTime::from_unix_micros(
        at.unix_micros() - i64::from(UNUSED_REGISTRATION_SECONDS) * 1_000_000,
    )
    .ok_or_else(|| format!("{} less 24 hours is not an event time", at.as_str()))?;
    let registrations_removed = store
        .remove_unused_dcr(&registered_by)
        .await
        .map_err(|e| format!("unused registrations: {e}"))?;
    let tenants = enumerate_tenants(store.pool())
        .await
        .map_err(|e| format!("tenant enumeration: {e}"))?;
    let mut sweep = ConnectionSweep {
        tenants: tenants.len(),
        registrations_removed,
        ..ConnectionSweep::default()
    };
    for tenant_id in tenants {
        let report = store
            .sweep_expired(tenant_id, at)
            .await
            .map_err(|e| format!("tenant {tenant_id}: {e}"))?;
        sweep.connections_removed += report.connections_removed;
        sweep.tokens_removed += report.tokens_removed;
        sweep.codes_cleared += report.codes_cleared;
        sweep.authorizations_removed += report.authorizations_removed;
        sweep.web_sessions_removed +=
            oml_app::ports::WebStore::web_sessions_sweep(store, tenant_id, at)
                .await
                .map_err(|e| format!("tenant {tenant_id} web sessions: {e}"))?;
    }
    Ok(sweep)
}

/// The `event` field of the log line each sweep writes (observability.md).
pub const EVENT_CONNECTION_SWEEP: &str = "connection_sweep";
/// The `event` field of the log line a failed sweep writes.
pub const EVENT_CONNECTION_SWEEP_FAILED: &str = "connection_sweep_failed";

/// Runs [`sweep_connections`] at the lead's start and every
/// [`CONNECTION_SWEEP_SECONDS`] after, on the system clock, logging
/// [`EVENT_CONNECTION_SWEEP`] with its counts or
/// [`EVENT_CONNECTION_SWEEP_FAILED`] with its reason. A failed sweep never
/// stops the lead or the next sweep.
pub fn spawn_connection_sweep(store: PgStore) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut ticks =
            tokio::time::interval(std::time::Duration::from_secs(CONNECTION_SWEEP_SECONDS));
        ticks.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            ticks.tick().await;
            match sweep_connections(&store, &SystemClock.now()).await {
                Ok(sweep) => tracing::info!(
                    event = EVENT_CONNECTION_SWEEP,
                    tenants = sweep.tenants,
                    registrations_removed = sweep.registrations_removed,
                    connections_removed = sweep.connections_removed,
                    tokens_removed = sweep.tokens_removed,
                    codes_cleared = sweep.codes_cleared,
                    authorizations_removed = sweep.authorizations_removed,
                    web_sessions_removed = sweep.web_sessions_removed,
                    "connections swept (ADR-0031 d5, d9, d10)"
                ),
                Err(reason) => tracing::error!(
                    event = EVENT_CONNECTION_SWEEP_FAILED,
                    %reason,
                    "CONNECTION SWEEP FAILED — the next sweep retries"
                ),
            }
        }
    })
}

/// How often [`spawn_recovery_sweep`] runs: a minute, so a recovery
/// completes at most a minute past its 72 hours and a cancellation lands
/// within a minute of the admin sign-in that causes it (ADR-0097 d19,
/// answer 22). Chosen, not measured.
pub const RECOVERY_SWEEP_SECONDS: u64 = 60;

/// The `event` field of the log line a sweep pass that completed, cancelled
/// or purged something writes (observability.md).
pub const EVENT_RECOVERY_SWEEP: &str = "recovery_sweep";
/// The `event` field of the log line a pass that failed in a tenant writes.
pub const EVENT_RECOVERY_SWEEP_FAILED: &str = "recovery_sweep_failed";
/// The `event` field of the log line the first pass that skipped its
/// signing acts, the lead's writes being closed, writes (ADR-0002 d7f).
pub const EVENT_RECOVERY_SWEEP_WRITES_CLOSED: &str = "recovery_sweep_writes_closed";

/// Runs the recovery sweep at the lead's start and every
/// [`RECOVERY_SWEEP_SECONDS`] after (ADR-0097 d19; answers 22, 24): over
/// every tenant, the authentication rows older than 30 days purged, a
/// requested recovery cancelled by an admin sign-in or completed after 72
/// hours, and each completion's email sent. The state is the database's,
/// so a restart resumes it, and each request completes once whichever
/// replica's pass reaches it first. A failed pass never stops the lead or
/// the next pass.
pub fn spawn_recovery_sweep(state: LeadState, store: PgStore) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut ticks =
            tokio::time::interval(std::time::Duration::from_secs(RECOVERY_SWEEP_SECONDS));
        ticks.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let mut told_closed = false;
        loop {
            ticks.tick().await;
            let tenants = match enumerate_tenants(store.pool()).await {
                Ok(tenants) => tenants,
                Err(e) => {
                    tracing::error!(
                        event = EVENT_RECOVERY_SWEEP_FAILED,
                        reason = %format!("tenant enumeration: {e}"),
                        "RECOVERY SWEEP FAILED — the next pass retries"
                    );
                    continue;
                }
            };
            let report = state.recovery_sweep(&tenants).await;
            if report.writes_closed && !told_closed {
                told_closed = true;
                tracing::warn!(
                    event = EVENT_RECOVERY_SWEEP_WRITES_CLOSED,
                    "the lead's writes are closed: the recovery sweep purges and records the day, and cancels, completes and revokes nothing until a start whose journal checks pass (ADR-0002 d7f)"
                );
            }
            if report.completed + report.cancelled + report.purged + report.revoked_unlinked > 0 {
                tracing::info!(
                    event = EVENT_RECOVERY_SWEEP,
                    completed = report.completed,
                    cancelled = report.cancelled,
                    purged = report.purged,
                    revoked_unlinked = report.revoked_unlinked,
                    "recovery sweep (ADR-0097 d19), and unlinked admin keys past their 30 days revoked (d21, d22)"
                );
            }
            for reason in &report.failed {
                tracing::error!(
                    event = EVENT_RECOVERY_SWEEP_FAILED,
                    %reason,
                    "RECOVERY SWEEP FAILED in a tenant — the next pass retries; doctor reports a recovery past its 72 hours"
                );
            }
        }
    })
}

/// How often [`spawn_upload_sweep`] runs: 5 minutes (ADR-0004 d3, as
/// amended 2026-11-17).
pub const UPLOAD_SWEEP_SECONDS: u64 = 5 * 60;

/// The `event` field of the log line a sweep that changed something
/// writes (observability.md).
pub const EVENT_UPLOAD_SWEEP: &str = "upload_sweep";
/// The `event` field of the log line a failed sweep writes.
pub const EVENT_UPLOAD_SWEEP_FAILED: &str = "upload_sweep_failed";

/// One upload sweep over every tenant (ADR-0004 d3, "Expiry"): each
/// tenant's expired sessions shredded and their objects removed, and the
/// totals the `uploads` doctor line reads. A tenant that fails is counted
/// and named in the returned reasons; the others are swept.
pub async fn sweep_uploads(
    app: &LeadApp,
    store: &PgStore,
) -> Result<
    (
        oml_transport_http::traffic::metrics::UploadTotals,
        u64,
        u64,
        Vec<String>,
    ),
    String,
> {
    let tenants = enumerate_tenants(store.pool())
        .await
        .map_err(|e| format!("tenant enumeration: {e}"))?;
    let mut totals = oml_transport_http::traffic::metrics::UploadTotals::default();
    let (mut changed, mut failures, mut reasons) = (0, 0, Vec::new());
    let mut stopped = 0;
    for tenant_id in &tenants {
        match app.sweep_uploads(*tenant_id).await {
            Ok(sweep) => {
                changed += sweep.expired + sweep.removed;
                failures += sweep.failures;
                for (state, n) in sweep.stats.by_state {
                    *totals.by_state.entry(state).or_default() += n;
                }
                totals.unbound_bytes += sweep.stats.unbound_bytes;
                totals.unswept += sweep.stats.unswept;
                totals.staging_stale += sweep.stats.staging_stale;
                stopped += sweep.imports_stopped;
            }
            Err(e) => {
                failures += 1;
                reasons.push(format!("tenant {tenant_id}: {e}"));
            }
        }
    }
    totals.stored_bytes = app.uploads_stored_bytes().await.unwrap_or(0);
    if stopped > 0 {
        tracing::warn!(
            event = EVENT_IMPORTS_STOPPED,
            stopped,
            "imports running for more than an hour that this process does not run ended failed; their staging keys are shredded (ADR-0084 I11)"
        );
    }
    Ok((totals, changed + stopped, failures, reasons))
}

/// The `event` field of the log line a sweep that ended stopped imports
/// writes (ADR-0084 I11).
pub const EVENT_IMPORTS_STOPPED: &str = "imports_stopped";

/// The `event` field of the log line a lead writes at start when the
/// directory `storage.url` names cannot be opened (ADR-0004 d3, note of
/// 2026-11-18).
pub const EVENT_UPLOAD_STORE_UNAVAILABLE: &str = "upload_store_unavailable";

/// The deployment's imports by state, how many used `allow_older`, how
/// many are stopped (I11) and the versions with an import's key and no
/// provenance (I14), for the `imports` doctor line (ADR-0084 d15). A tenant
/// that fails to read is left out of the totals.
pub async fn import_totals(app: &LeadApp, store: &PgStore) -> oml_app::types::ImportStats {
    let mut totals = oml_app::types::ImportStats::default();
    let Ok(tenants) = enumerate_tenants(store.pool()).await else {
        return totals;
    };
    for tenant_id in tenants {
        if let Ok(stats) = app.import_stats(tenant_id).await {
            for (state, n) in stats.by_state {
                *totals.by_state.entry(state).or_default() += n;
            }
            totals.allow_older += stats.allow_older;
            totals.stopped += stats.stopped;
            totals.unprovenanced += stats.unprovenanced;
            totals.erasure_notices += stats.erasure_notices;
        }
    }
    totals
}

/// The `event` field of the log line a tenant whose fix and binding
/// gauges failed to read writes at a sweep (finding server-new-2).
pub const EVENT_FIX_SWEEP_FAILED: &str = "fix_sweep_failed";

/// The deployment's unconfirmed admin fixes and the oldest one's age, and
/// its live reading keys by binding, for the gauges (ADR-0089 d15; ADR-0085
/// d12), from [`oml_app::App::fix_gauges`]'s two reads per tenant, with the
/// number of tenants that failed to read. A tenant that fails is left out
/// of the totals and logged under [`EVENT_FIX_SWEEP_FAILED`] with its
/// reason; a failed tenant enumeration is logged the same way, counts one
/// and answers no totals, so [`record_fix_sweep`] keeps the gauges' last
/// values (finding r2-new-4).
pub async fn fix_totals(app: &LeadApp, store: &PgStore) -> (Option<oml_app::app::FixStats>, u64) {
    let mut totals = oml_app::app::FixStats::default();
    let tenants = match enumerate_tenants(store.pool()).await {
        Ok(tenants) => tenants,
        Err(e) => {
            tracing::error!(
                event = EVENT_FIX_SWEEP_FAILED,
                reason = %format!("tenant enumeration: {e}"),
                "FIX GAUGES NOT READ — the fix and binding gauges keep their last values; the next sweep retries"
            );
            return (None, 1);
        }
    };
    let mut failed = 0;
    for tenant_id in tenants {
        match app.fix_gauges(tenant_id).await {
            Ok(stats) => {
                totals.unconfirmed += stats.unconfirmed;
                totals.oldest_unconfirmed_seconds = totals
                    .oldest_unconfirmed_seconds
                    .max(stats.oldest_unconfirmed_seconds);
                totals.keys_tip += stats.keys_tip;
                totals.keys_latest += stats.keys_latest;
                totals.keys_pin += stats.keys_pin;
            }
            Err(e) => {
                failed += 1;
                tracing::error!(
                    event = EVENT_FIX_SWEEP_FAILED,
                    tenant_id = %tenant_id,
                    reason = %e,
                    "FIX GAUGES NOT READ for a tenant — this sweep's fix and binding gauges leave it out; the next sweep retries"
                );
            }
        }
    }
    (Some(totals), failed)
}

/// Sets the fix and binding gauges from one sweep's totals, and counts
/// the tenants that failed to read (ADR-0089 d15; ADR-0085 d12). A sweep
/// with no totals, whose tenant list could not be read, leaves every gauge
/// at its last value, as its log line says (finding r2-new-4).
pub fn record_fix_sweep(
    metrics: &oml_transport_http::traffic::Metrics,
    fixes: Option<&oml_app::app::FixStats>,
    failed: u64,
) {
    metrics.fix_sweep_failed(failed);
    if let Some(fixes) = fixes {
        metrics.fix_sweep(fixes.unconfirmed, fixes.oldest_unconfirmed_seconds);
        metrics.binding_sweep(fixes.keys_tip, fixes.keys_latest, fixes.keys_pin);
    }
}

/// Runs [`sweep_uploads`] at the lead's start and every
/// [`UPLOAD_SWEEP_SECONDS`] after, setting the upload gauges and logging
/// [`EVENT_UPLOAD_SWEEP`] when it shredded or removed something, or
/// [`EVENT_UPLOAD_SWEEP_FAILED`] with the reasons. A failed sweep never
/// stops the lead or the next sweep.
pub fn spawn_upload_sweep(
    app: Arc<LeadApp>,
    store: PgStore,
    metrics: Arc<oml_transport_http::traffic::Metrics>,
    objects: Arc<objects::LazyObjects>,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut ticks = tokio::time::interval(std::time::Duration::from_secs(UPLOAD_SWEEP_SECONDS));
        ticks.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            ticks.tick().await;
            // Each sweep tries to open a store the lead could not open yet,
            // and says which kind of failure keeps it closed (ADR-0004 d3,
            // note of 2026-11-18).
            let opened = tokio::task::spawn_blocking({
                let objects = Arc::clone(&objects);
                move || objects.probe().err().map(|f| f.kind)
            })
            .await
            .unwrap_or(Some("other"));
            metrics.upload_store(opened);
            // The sweep first ends stopped imports (I11), so the gauges
            // read after it.
            let swept = sweep_uploads(&app, &store).await;
            let imports = import_totals(&app, &store).await;
            metrics.import_sweep(
                &imports.by_state,
                imports.allow_older,
                imports.stopped,
                imports.unprovenanced,
                imports.erasure_notices,
            );
            let (fixes, fixes_failed) = fix_totals(&app, &store).await;
            record_fix_sweep(&metrics, fixes.as_ref(), fixes_failed);
            match swept {
                Ok((totals, changed, failures, reasons)) => {
                    metrics.upload_sweep(&totals, failures);
                    if failures > 0 {
                        tracing::error!(
                            event = EVENT_UPLOAD_SWEEP_FAILED,
                            failures,
                            reasons = %reasons.join("; "),
                            "UPLOAD SWEEP FAILED for some sessions — their keys are shredded first, and the next sweep removes what is left"
                        );
                    } else if changed > 0 {
                        tracing::info!(
                            event = EVENT_UPLOAD_SWEEP,
                            changed,
                            unswept = totals.unswept,
                            "upload sessions swept (ADR-0004 d3)"
                        );
                    }
                }
                Err(reason) => {
                    metrics.upload_sweep(&Default::default(), 1);
                    tracing::error!(
                        event = EVENT_UPLOAD_SWEEP_FAILED,
                        %reason,
                        "UPLOAD SWEEP FAILED — the next sweep retries"
                    );
                }
            }
        }
    })
}

/// How often [`spawn_usage_rollup`] runs [`roll_up_usage`]: an hour, so a
/// closed day's ledger rows land within the hour after midnight UTC
/// (ADR-0071 d4).
pub const USAGE_ROLLUP_SECONDS: u64 = 60 * 60;

/// The `event` field of the log line each rollup writes (observability.md).
pub const EVENT_USAGE_ROLLUP: &str = "usage_rollup";
/// The `event` field of the log line a failed rollup writes.
pub const EVENT_USAGE_ROLLUP_FAILED: &str = "usage_rollup_failed";
/// The `event` field of the log line recall counts that could not be
/// written leave (observability.md; ADR-0071 d8).
pub const EVENT_RECALL_COUNTS_LOST: &str = "usage_recall_counts_lost";

/// The profile an account with none assigned is on (ADR-0071 d5): the
/// sign-up tenant's id and `quota.signup_profile`; `None` without sign-up,
/// where such an account is under no limits. The ledger writes it beside
/// each day's counts.
pub type UnassignedProfile = Option<(uuid::Uuid, String)>;

/// One usage rollup at `at` over every tenant (ADR-0071 d4): each
/// tenant's closed days appended to the ledger, each row naming the
/// profile its account is on, `unassigned`'s in its tenant where no admin
/// assigned one, and its expired rows deleted. Returns the tenants and the
/// rows appended. A failed tenant fails the pass with its reason; the next
/// pass appends what it missed.
pub async fn roll_up_usage(
    store: &PgStore,
    at: &EventTime,
    unassigned: &UnassignedProfile,
) -> Result<(usize, u64), String> {
    let tenants = enumerate_tenants(store.pool())
        .await
        .map_err(|e| format!("tenant enumeration: {e}"))?;
    let mut rows = 0;
    for tenant_id in &tenants {
        rows += store
            .roll_up_usage(
                *tenant_id,
                at,
                unassigned
                    .as_ref()
                    .filter(|(tenant, _)| tenant == tenant_id)
                    .map(|(_, profile)| profile.as_str()),
            )
            .await
            .map_err(|e| format!("tenant {tenant_id}: {e}"))?;
    }
    Ok((tenants.len(), rows))
}

/// Runs [`roll_up_usage`] at the lead's start and every
/// [`USAGE_ROLLUP_SECONDS`] after, on the system clock, logging
/// [`EVENT_USAGE_ROLLUP`] or [`EVENT_USAGE_ROLLUP_FAILED`] with its reason.
/// A failed pass never stops the lead or the next pass.
pub fn spawn_usage_rollup(
    store: PgStore,
    unassigned: UnassignedProfile,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut ticks = tokio::time::interval(std::time::Duration::from_secs(USAGE_ROLLUP_SECONDS));
        ticks.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            ticks.tick().await;
            match roll_up_usage(&store, &SystemClock.now(), &unassigned).await {
                Ok((tenants, rows)) => tracing::info!(
                    event = EVENT_USAGE_ROLLUP,
                    tenants,
                    rows,
                    "usage rolled up (ADR-0071 d4)"
                ),
                Err(reason) => tracing::error!(
                    event = EVENT_USAGE_ROLLUP_FAILED,
                    %reason,
                    "USAGE ROLLUP FAILED — the next pass appends what it missed"
                ),
            }
        }
    })
}

// ---------------------------------------------------------------------------
// The composed state
// ---------------------------------------------------------------------------

/// The store the lead composes: the Postgres adapter, every port call timed
/// into the running request (ADR-0042 d14).
pub type LeadStore = Timed<PgStore>;
pub type LeadApp = App<LeadStore, LeadSigner, SystemClock, OsIds, RuleScanner>;
pub type LeadState = ApiState<LeadStore, LeadSigner, SystemClock, OsIds, RuleScanner>;

/// A `/readyz` probe over the composition's own pool.
#[must_use]
pub fn pg_ping(pool: PgPool) -> DbPing {
    Arc::new(move || {
        let pool = pool.clone();
        Box::pin(async move { sqlx::query("SELECT 1").execute(&pool).await.is_ok() })
    })
}

/// The lead's app: one store handle and the signer, which exists only here
/// (ADR-0023 d13).
#[must_use]
pub fn lead_app(store: &PgStore, signing_key: SigningKey) -> LeadApp {
    // The lead's default search where the store can run it; a store probed
    // before 0020 created `pg_trgm` serves the app's keyword pipelines. The
    // start sets the configured search after refusing what the store cannot
    // run (ADR-0049 d8).
    let search = default_search();
    let search = if search.require_supported(&store.retrievers()).is_ok() {
        search
    } else {
        SearchConfig::default()
    };
    App::new(
        Timed::new(store.clone()),
        LeadSigner::new(signing_key),
        SystemClock,
        OsIds,
        RuleScanner,
    )
    .with_observer(Arc::new(ScopeObserver))
    .with_search(search)
    .with_formats(oml_format::compiled())
}

/// The lead composition: one store handle drives the app and the transport's
/// head reads; the signer exists only here (ADR-0023 d13).
#[must_use]
pub fn lead_state(
    store: &PgStore,
    signing_key: SigningKey,
    db_ping: DbPing,
    fork_check_ok: bool,
    enrollment_token: Option<String>,
) -> LeadState {
    lead_state_over(
        lead_app(store, signing_key),
        store,
        db_ping,
        fork_check_ok,
        enrollment_token,
    )
}

/// [`lead_state`] over an app the caller composed, as a test composes one
/// with an object store (ADR-0004 d3, as amended 2026-11-17).
pub fn lead_state_over(
    app: LeadApp,
    store: &PgStore,
    db_ping: DbPing,
    fork_check_ok: bool,
    enrollment_token: Option<String>,
) -> LeadState {
    composed(
        Arc::new(app),
        store,
        db_ping,
        fork_check_ok,
        enrollment_token,
        PinnedFetcher,
        Traffic::default(),
    )
}

/// The state over `app`, its authorize page reading client documents
/// through `fetcher` behind the one [`CappedFetcher`] the lead composes:
/// the 16 slots, one per host name and one per resolved address, and the
/// address allow-list before any connection (ADR-0031 d5).
fn composed<F: DocumentFetcher + 'static>(
    app: Arc<LeadApp>,
    store: &PgStore,
    db_ping: DbPing,
    fork_check_ok: bool,
    enrollment_token: Option<String>,
    fetcher: F,
    traffic: Traffic,
) -> LeadState {
    ApiState::new(
        app,
        Timed::new(store.clone()),
        db_ping,
        fork_check_ok,
        enrollment_token,
    )
    .with_build(build_info())
    .with_document_fetcher(CappedFetcher::new(fetcher))
    .with_traffic(traffic)
}

/// What the lead's start decided before it serves: the boot order after the
/// keyring, per deployment.md and ADR-0002 d7 — the tenants, the fork check,
/// the names, the enrollment token and the router built on them.
pub struct LeadStart {
    /// Every tenant the start found.
    pub tenants: Vec<Uuid>,
    /// The startup fork check: on a failure the router refuses writes and
    /// `/readyz` answers 503 (ADR-0002 d7).
    pub fork_check: Result<(), String>,
    /// The chains the start named, one `system.names_assigned` each, or why
    /// a row is left with no name, in which case the router serves no
    /// request (ADR-0026 d11).
    pub names: Result<Vec<AssignedNames>, String>,
    /// The startup former-names check: on a failure `/readyz` answers 503
    /// naming `former_names` (ADR-0091 d4).
    pub former_names: Result<(), String>,
    /// The single-use enrollment token, minted against an empty deployment
    /// whose fork check passed (deployment.md bootstrap).
    pub enrollment_token: Option<String>,
    pub router: Router,
    /// The recall meter's queue, which `main` writes out at a graceful stop
    /// (ADR-0071 d8).
    pub recall_meter: Arc<oml_pg::recall_meter::PgRecallMeter>,
    /// Each tenant's chain check, from its checkpoint (ADR-0002 d7j).
    pub journal_checks: Vec<journal_verify::TenantCheck>,
}

/// How long a graceful stop waits for the recall meter's writer: the
/// operator's choice, unmeasured. Past it the counts left are told of as
/// lost and the process ends.
pub const RECALL_FLUSH_AT_STOP: std::time::Duration = std::time::Duration::from_secs(5);

/// The lead's start over a migrated store, `main`'s and the tests' alike:
/// enumerate the tenants, run the fork check, then name every row that
/// predates names, mint the enrollment token against an empty deployment,
/// and build the router on what they found, with the OAuth routes where
/// `oauth_issuer` is set (ADR-0031 d1), its authorize page fetching client
/// documents over the network through [`PinnedFetcher`] (ADR-0031 d5).
/// Only a failed tenant enumeration fails the start.
pub async fn start_lead(
    store: &PgStore,
    signing_key: SigningKey,
    oauth_issuer: Option<Issuer>,
) -> Result<LeadStart, String> {
    start_lead_with(
        store,
        signing_key,
        oauth_issuer,
        PinnedFetcher,
        Traffic::default(),
        None,
        oml_app::domain::brief::BRIEF_MAX_TOKENS_DEFAULT,
        None,
        None,
    )
    .await
}

/// [`start_lead`] with `fetcher` as the outbound adapter under the fetch
/// caps in place of [`PinnedFetcher`], so a test sees what the composed
/// page asks of the network without reaching it, and the request line
/// configured by `traffic` (ADR-0042 d7), as `main` starts it.
#[allow(
    clippy::too_many_arguments,
    reason = "one argument per setting main composes"
)]
pub async fn start_lead_with<F: DocumentFetcher + 'static>(
    store: &PgStore,
    signing_key: SigningKey,
    oauth_issuer: Option<Issuer>,
    fetcher: F,
    traffic: Traffic,
    web: Option<WebPages>,
    brief_max_tokens: u64,
    search: Option<SearchConfig>,
    reranker: Option<Arc<dyn oml_app::ports::Reranker>>,
) -> Result<LeadStart, String> {
    start_lead_with_models(
        store,
        signing_key,
        oauth_issuer,
        fetcher,
        traffic,
        web,
        brief_max_tokens,
        search,
        reranker,
        None,
        WebClient::default(),
        false,
        None,
        None,
    )
    .await
}

/// [`start_lead_with`], with the learned sparse encoder the sparse
/// pipelines read (ADR-0052 d16): a configuration serving one without it
/// stops the start, naming the setting.
///
/// # Errors
///
/// As [`start_lead_with`].
#[allow(
    clippy::too_many_arguments,
    reason = "one argument per setting main composes"
)]
pub async fn start_lead_with_models<F: DocumentFetcher + 'static>(
    store: &PgStore,
    signing_key: SigningKey,
    oauth_issuer: Option<Issuer>,
    fetcher: F,
    traffic: Traffic,
    web: Option<WebPages>,
    brief_max_tokens: u64,
    search: Option<SearchConfig>,
    reranker: Option<Arc<dyn oml_app::ports::Reranker>>,
    sparse: Option<Arc<dyn oml_app::ports::SparseEncoder>>,
    web_client: WebClient,
    shared: bool,
    profiles: Option<oml_app::types::QuotaProfiles>,
    uploads: Option<UploadSettings>,
) -> Result<LeadStart, String> {
    start_lead_hosted(
        store,
        signing_key,
        oauth_issuer,
        fetcher,
        traffic,
        web,
        brief_max_tokens,
        search,
        reranker,
        sparse,
        web_client,
        shared,
        profiles,
        uploads,
        host::HostVerbs::default(),
        None,
    )
    .await
}

/// [`start_lead_with_models`] with the host verbs `main` composes
/// (ADR-0097 d19, d20): each start writes the tenants' operator tokens
/// under `host.token_dir`, and the settlement and recovery emails go to
/// `host.mailer`. A token that cannot be written is logged as
/// [`host::EVENT_OPERATOR_TOKENS_UNWRITTEN`], and the lead serves with the
/// operator route refusing every call.
///
/// # Errors
///
/// As [`start_lead_with`].
#[allow(
    clippy::too_many_arguments,
    reason = "one argument per setting main composes"
)]
pub async fn start_lead_hosted<F: DocumentFetcher + 'static>(
    store: &PgStore,
    signing_key: SigningKey,
    oauth_issuer: Option<Issuer>,
    fetcher: F,
    traffic: Traffic,
    web: Option<WebPages>,
    brief_max_tokens: u64,
    search: Option<SearchConfig>,
    reranker: Option<Arc<dyn oml_app::ports::Reranker>>,
    sparse: Option<Arc<dyn oml_app::ports::SparseEncoder>>,
    web_client: WebClient,
    shared: bool,
    profiles: Option<oml_app::types::QuotaProfiles>,
    uploads: Option<UploadSettings>,
    host: host::HostVerbs,
    previous_key: Option<oml_app::app::PreviousJournalKey>,
) -> Result<LeadStart, String> {
    // The retrievers the database can run decide which pipelines may be
    // served: a configuration naming one it cannot run stops the start,
    // naming the pipeline and what is missing (ADR-0049 d8).
    let store = &store
        .clone()
        .with_search_probe()
        .await
        .map_err(|e| format!("search probe: {e}"))?;
    let search = search.unwrap_or_else(default_search);
    search
        .require_supported(&store.retrievers())
        .map_err(|e| e.to_string())?;
    // A reranking pipeline is served only with its model loaded (ADR-0053
    // d8).
    search
        .require_reranker(reranker.is_some())
        .map_err(|e| e.to_string())?;
    // A sparse pipeline is served only with its encoder loaded, never by
    // another pipeline in its name (ADR-0052 d16).
    search
        .require_sparse(sparse.is_some())
        .map_err(|e| e.to_string())?;
    // A lead serving no sparse pipeline turns every tenant's sparse queue
    // off and empties it, so nothing is queued for an encoder no one runs;
    // one serving one turns them on through its encoder's backfill
    // (ADR-0052 d15, HIGH-1 on review).
    if !search.needs_sparse() {
        let off = store
            .sparse_off()
            .await
            .map_err(|e| format!("search.sparse: turning the queue off: {e}"))?;
        if off > 0 {
            tracing::info!(
                event = "sparse_queue_off",
                tenants = off,
                "no sparse pipeline is served: the learned sparse queue is off and empty"
            );
        }
    }
    let tenants = enumerate_tenants(store.pool())
        .await
        .map_err(|e| format!("tenant enumeration: {e}"))?;
    // A chain whose head an earlier key signed gets its rotation before the
    // fork check reads it; one that cannot fails the check, named
    // (ADR-0002, the amendment of 2026-12-03, d7b to d7d).
    let (journal_key, key_chains) = journal_key_at_start_counted(
        store,
        &signing_key,
        &tenants,
        previous_key,
        host.token_dir.as_deref(),
    )
    .await;
    // Every chain from its trusted checkpoint (ADR-0002 d7j). A start
    // refused journal_key_changed reads every chain whole here and writes
    // no checkpoint (B5, as J4 of the note of 2026-12-08 amends it).
    let checks = if journal_key.is_ok() {
        journal_verify::startup_checks(
            &journal_verify::ChainVerifier::new(
                store,
                &signing_key,
                previous_key.map(|p| p.public_key),
            )
            .markers(host.token_dir.as_deref()),
            &tenants,
        )
        .await
    } else {
        let (fork, former_names) =
            startup_journal_checks(store, signing_key.verifying_key(), &tenants).await;
        journal_verify::JournalChecks {
            fork,
            former_names,
            stats: journal_verify::CheckpointStats::default(),
            tenants: Vec::new(),
        }
    };
    let (fork_check, former_names) = (checks.fork.clone(), checks.former_names.clone());
    // The chain-unverified markers, read before writes open: a break whose
    // checkpoint a check could not delete keeps writes closed across every
    // restart until a passing full run removes its marker (ADR-0002 d7j,
    // the note of 2026-12-08, J6).
    let markers = host
        .token_dir
        .as_deref()
        .map(|dir| journal_verify::start_markers(dir, &tenants))
        .unwrap_or_default();
    let fork_check = match fork_check {
        Ok(()) if markers.closes() => Err(if markers.unread {
            "chain_unverified: the chain-unverified markers could not be read".to_owned()
        } else {
            format!(
                "chain_unverified: {} chain-unverified markers ({} naming no tenant this server holds); a passing oml doctor --journal-key --full removes them",
                markers.markers, markers.unknown
            )
        }),
        other => other,
    };
    let fork_check = match &journal_key {
        Ok(()) => fork_check,
        Err((refusal, detail)) => {
            tracing::error!(
                event = EVENT_JOURNAL_KEY_CHANGED,
                refusal = refusal.as_str(),
                %detail,
                "the journal key changed and no rotation was journalled: set journal.previous_public_key and journal.previous_key_cross_sig, or restore the previous key"
            );
            Err(format!("journal_key_changed: {detail}"))
        }
    };
    // A tenant whose default this lead does not serve gets the deployment's
    // default, marked in each answer; the start names it for the operator,
    // who alone can serve it again (ADR-0049 d15).
    let scan = unserved_tenant_defaults(store, &tenants, &search).await;
    for (tenant, error) in &scan.unread {
        tracing::warn!(
            event = "search_tenant_default_unread",
            tenant = %tenant,
            error = %error,
            "a tenant's default search pipeline could not be read at start; the start goes on, and its recalls report any fallback in each answer"
        );
    }
    for (tenant, pipeline) in &scan.unserved {
        tracing::warn!(
            event = "search_tenant_default_unserved",
            tenant = %tenant,
            pipeline = %pipeline,
            deployment_default = search.default_pipeline().as_str(),
            "a tenant's default search pipeline is not in search.enabled: its recalls naming no pipeline run the deployment's default, marked search.fallback tenant_default_unserved"
        );
    }
    let journal_verifier = journal_verify::LeadJournalVerifier::new(
        store.clone(),
        signing_key.clone(),
        previous_key.map(|p| p.public_key),
        key_chains,
        checks.stats.clone(),
    )
    .markers(host.token_dir.clone(), tenants.clone());
    let app = lead_app(store, signing_key)
        .with_brief_max_tokens(brief_max_tokens)
        .with_search(search);
    let app = match reranker {
        Some(reranker) => app.with_reranker(reranker),
        None => app,
    };
    // Each recall's event, and what its reader did next, go to a bounded
    // queue a task writes off the recall's path, counted on the metrics
    // listener (ADR-0054 d1, d2).
    let meter: Arc<dyn oml_app::ports::TelemetryMeter> = Arc::clone(traffic.metrics()) as _;
    // The scan's findings by rule, read at each scrape (ADR-0065 d11).
    traffic.metrics().with_scan_counts(scan_counts);
    let (telemetry, _writer) = PgTelemetry::spawn(store.pool().clone(), meter);
    let app = app.with_telemetry(telemetry);
    // A recall hands its count to this queue and never waits on its
    // account's counter row (ADR-0071 d2, d8).
    // Lost counts are a log event and a metric (ADR-0071 d8).
    let lost_metric = Arc::clone(traffic.metrics());
    let (recall_meter, _counts) = oml_pg::recall_meter::PgRecallMeter::spawn(
        store.clone(),
        Arc::new(move |count, reason| {
            lost_metric.recall_counts_lost(count);
            tracing::warn!(
                event = EVENT_RECALL_COUNTS_LOST,
                count,
                %reason,
                "RECALL COUNTS LOST — the month's recalls meter reads low by them (ADR-0071 d8)"
            );
        }),
    );
    let app = app.with_recall_meter(Arc::clone(&recall_meter) as _);
    let app = match sparse {
        Some(sparse) => app.with_sparse_encoder(sparse),
        None => app,
    };
    let app = match oauth_issuer {
        Some(issuer) => app.with_oauth_issuer(issuer),
        None => app,
    };
    let app = app.with_shared(shared);
    // Open sign-up and the quotas of its tenant (ADR-0068 d1): an issuer
    // that is not a live admin key of that tenant stops the start.
    let signup = web.as_ref().and_then(|w| w.signup_policy().cloned());
    // The quota profiles (ADR-0071 d5): the configuration's, or `default`
    // alone with the sign-up policy's limits.
    let profiles = profiles.unwrap_or_else(|| {
        oml_app::types::QuotaProfiles::only(signup.as_ref().map(|p| p.quotas).unwrap_or_default())
    });
    let app = app.with_quota_profiles(profiles);
    let app = match signup {
        Some(policy) => app.with_signup(policy),
        None => app,
    };
    app.check_signup_policy().await?;
    // Upload sessions keep their parts in the local directory
    // `storage.url` names, created owner-only on first use (ADR-0004 d3, as
    // amended 2026-11-17): one the lead cannot open is a warning, never a
    // stopped start, and every upload answers `upload.storage_failed` until
    // it opens (note of 2026-11-18). A lead started without the settings
    // answers every upload the same.
    let objects = uploads
        .as_ref()
        .map(|settings| Arc::new(objects::LazyObjects::new(&settings.storage_dir)));
    if let Some(objects) = &objects {
        let unavailable = objects.probe().err();
        if let Some(failure) = &unavailable {
            tracing::warn!(
                event = EVENT_UPLOAD_STORE_UNAVAILABLE,
                reason = %failure.reason,
                "UPLOAD STORE UNAVAILABLE — the lead serves every other route, and every upload answers upload.storage_failed until storage.url names a directory it can write (ADR-0004 d3)"
            );
        }
        traffic
            .metrics()
            .upload_store(unavailable.as_ref().map(|f| f.kind));
    }
    let app = match (&uploads, &objects) {
        (Some(settings), Some(objects)) => app.with_uploads(
            Arc::clone(objects) as _,
            settings.max_bytes,
            settings.tenant_max_bytes,
        ),
        _ => app,
    };
    // The naming signs, and the lead never signs on top of a fork (ADR-0002
    // d7): after a failed fork check the start only reads whether a row has
    // no name. The one writes-open state closes here, so nothing this start
    // composes seals on a refused chain (d7f).
    // Closed, the state names why, for the header every answer carries and
    // each refused write's remedy (d7k).
    match (&journal_key, &fork_check) {
        (Err((refusal, _)), _) => app.close_writes(oml_app::app::WritesClosed {
            cause: oml_app::app::WritesClosedCause::JournalKeyChanged,
            detail: Some(refusal.as_str()),
        }),
        (Ok(()), Err(_)) if markers.closes() => app.close_writes(oml_app::app::WritesClosed {
            cause: oml_app::app::WritesClosedCause::ForkCheckFailed,
            detail: Some(oml_transport_http::journal_key::CHAIN_UNVERIFIED),
        }),
        (Ok(()), Err(_)) => app.close_writes(oml_app::app::WritesClosed::FORK_CHECK_FAILED),
        (Ok(()), Ok(_)) => app.set_writes_open(true),
    }
    let names = if fork_check.is_ok() {
        startup_names(&app, store, &tenants).await
    } else {
        startup_names_check(store, &tenants)
            .await
            .map(|()| Vec::new())
    };
    let enrollment_token = (tenants.is_empty() && fork_check.is_ok()).then(mint_enrollment_token);
    let app = Arc::new(app);
    if let Some(objects) = objects {
        let _sweep = spawn_upload_sweep(
            Arc::clone(&app),
            store.clone(),
            Arc::clone(traffic.metrics()),
            objects,
        );
    }
    let state = composed(
        app,
        store,
        pg_ping(store.pool().clone()),
        fork_check.is_ok(),
        enrollment_token.clone(),
        fetcher,
        traffic,
    );
    let state = match web {
        Some(pages) => state.with_web(pages),
        None => state,
    };
    // The operator tokens of this start, one per tenant (ADR-0097 d19;
    // answer 13): never printed, logged or journalled.
    let tokens = match &host.token_dir {
        None => oml_transport_http::operator::OperatorTokens::default(),
        Some(dir) => match host::write_operator_tokens(dir, &tenants) {
            Ok(tokens) => {
                tracing::info!(
                    event = "operator_tokens_written",
                    tenants = tokens.len(),
                    dir = %dir.display(),
                    "operator tokens written, one per tenant, 0600"
                );
                tokens
            }
            Err(reason) => {
                tracing::error!(
                    event = host::EVENT_OPERATOR_TOKENS_UNWRITTEN,
                    reason = %reason,
                    "OPERATOR TOKENS NOT WRITTEN — oml operator settle is refused until a start writes them (operator.token_dir)"
                );
                oml_transport_http::operator::OperatorTokens::failed()
            }
        },
    };
    let state = state.with_operator_tokens(tokens);
    // The deployment token of this start, beside the tenants' (the note of
    // 2026-12-06 on ADR-0097 answer 13): never printed, logged or
    // journalled; the journal-key routes admit it alone (ADR-0002 d7i).
    let state = match &host.token_dir {
        None => state,
        Some(dir) => match host::write_deployment_token(dir) {
            Ok(token) => {
                tracing::info!(
                    event = "deployment_token_written",
                    dir = %dir.display(),
                    "the deployment token written, 0600"
                );
                state.with_deployment_token(token)
            }
            Err(reason) => {
                tracing::error!(
                    event = host::EVENT_DEPLOYMENT_TOKEN_WRITE_FAILED,
                    reason = %reason,
                    "DEPLOYMENT TOKEN NOT WRITTEN — the journal-key routes accept no caller until a start writes it (operator.token_dir)"
                );
                state.with_deployment_token(
                    oml_transport_http::journal_key::DeploymentToken::failed(),
                )
            }
        },
    };
    let state = state.with_journal_verifier(Arc::new(journal_verifier));
    let state = match host.mailer {
        Some(mailer) => state.with_mailer(mailer),
        None => state,
    };
    // The recovery sweep, where the start writes operator tokens: a
    // recovery is requested only with one (ADR-0097 d19; answers 22, 24).
    if host.token_dir.is_some() {
        let _sweep = spawn_recovery_sweep(state.clone(), store.clone());
    }
    let router = state
        .with_web_client(web_client)
        .with_names_assigned(names.is_ok())
        .with_former_names(former_names.as_ref().err().cloned())
        .with_journal_key(journal_key.as_ref().err().map(|(r, _)| r.as_str()))
        .into_router();
    Ok(LeadStart {
        tenants,
        fork_check,
        names,
        former_names,
        enrollment_token,
        router,
        recall_meter,
        journal_checks: checks.tenants,
    })
}

/// The lead's subscriber: every line `tracing-subscriber`'s JSON format,
/// `timestamp` (RFC 3339, UTC), `level`, `target`, then the event's fields
/// at the top level, and no span fields, on the writer argument, which `main` sets to
/// stderr: stdout is the show-once enrollment token's (ADR-0042 d1).
pub fn log_subscriber<W>(writer: W) -> impl tracing::Subscriber + Send + Sync
where
    W: for<'a> tracing_subscriber::fmt::MakeWriter<'a> + Send + Sync + 'static,
{
    exporting_subscriber(writer, None)
}

/// [`log_subscriber`], and while trace export is on, every span exported
/// through `tracer` as well (ADR-0042 d13).
pub fn exporting_subscriber<W>(
    writer: W,
    tracer: Option<opentelemetry_sdk::trace::Tracer>,
) -> impl tracing::Subscriber + Send + Sync
where
    W: for<'a> tracing_subscriber::fmt::MakeWriter<'a> + Send + Sync + 'static,
{
    use tracing_subscriber::layer::SubscriberExt as _;
    let lines = tracing_subscriber::fmt::layer()
        .json()
        .flatten_event(true)
        .with_current_span(false)
        .with_span_list(false)
        .with_writer(writer);
    let spans = tracer.map(|t| tracing_opentelemetry::layer().with_tracer(t));
    tracing_subscriber::registry()
        .with(tracing_subscriber::filter::LevelFilter::INFO)
        .with(lines)
        .with(spans)
}

/// This binary's build, as `build.rs` captured it (http-api.md "Health").
#[must_use]
pub fn build_info() -> BuildInfo {
    BuildInfo {
        version: env!("CARGO_PKG_VERSION").to_owned(),
        commit: env!("OML_BUILD_COMMIT").to_owned(),
        commit_time: env!("OML_BUILD_COMMIT_TIME").to_owned(),
        build_time: env!("OML_BUILD_TIME").to_owned(),
        rustc: env!("OML_BUILD_RUSTC").to_owned(),
        target: env!("OML_BUILD_TARGET").to_owned(),
        profile: env!("OML_BUILD_PROFILE").to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    /// A sweep whose tenant list could not be read leaves the fix and
    /// binding gauges at their last values, as its log line says, and
    /// counts the failure (ADR-0089 d15; finding r2-new-4).
    #[test]
    fn a_sweep_that_cannot_list_tenants_keeps_the_fix_and_binding_gauges() {
        let metrics = oml_transport_http::traffic::Metrics::default();
        let read = oml_app::app::FixStats {
            unconfirmed: 3,
            oldest_unconfirmed_seconds: 120,
            keys_tip: 4,
            keys_latest: 5,
            keys_pin: 6,
            ..Default::default()
        };
        record_fix_sweep(&metrics, Some(&read), 0);
        let before = metrics.encode();
        record_fix_sweep(&metrics, None, 1);
        let after = metrics.encode();
        for line in [
            "oml_admin_fixes_unconfirmed 3",
            "oml_key_bindings{binding=\"tip\"} 4",
            "oml_key_bindings{binding=\"latest\"} 5",
            "oml_key_bindings{binding=\"pin\"} 6",
        ] {
            assert!(before.contains(line), "{line} before: {before}");
            assert!(after.contains(line), "{line} kept: {after}");
        }
        assert!(
            after.contains("oml_fix_sweep_failures_total 1"),
            "the failure is counted: {after}"
        );
    }

    fn env_of(pairs: &[(&str, &str)]) -> HashMap<String, String> {
        pairs
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect()
    }

    #[test]
    fn env_names_are_mechanical() {
        assert_eq!(env_name("postgres.url"), "OML_POSTGRES__URL");
        assert_eq!(env_name("server.listen"), "OML_SERVER__LISTEN");
        assert_eq!(
            env_name("uploads.max_attachment_size"),
            "OML_UPLOADS__MAX_ATTACHMENT_SIZE"
        );
    }

    #[test]
    fn precedence_is_defaults_file_env() {
        let file = "[postgres]\nurl = \"postgres://file/db\"\nowner_url = \"postgres://owner@file/db\"\n[server]\nlisten = \"0.0.0.0:9999\"\n";
        // file over defaults
        let cfg = Config::from_sources(Some(file), &|_| None).expect("file config loads");
        assert_eq!(cfg.postgres_url, "postgres://file/db");
        assert_eq!(cfg.listen, "0.0.0.0:9999");
        assert_eq!(cfg.keyring_path, PathBuf::from("oml-keyring")); // default
        // env over file
        let env = env_of(&[("OML_POSTGRES__URL", "postgres://env/db")]);
        let cfg = Config::from_sources(Some(file), &|k| env.get(k).cloned())
            .expect("env-over-file config loads");
        assert_eq!(cfg.postgres_url, "postgres://env/db");
        assert_eq!(cfg.listen, "0.0.0.0:9999");
    }

    /// The mail relay is off with no `mail.*` set, on with a host and a
    /// sender, port 25 unless named, and one without the other, a port
    /// alone, a bad port or a bad sender stops the start (ADR-0097 d20;
    /// answer 14). `operator.token_dir` defaults to `oml-operator` (d19).
    #[test]
    fn the_mail_relay_needs_a_host_and_a_sender_and_the_token_dir_has_a_default() {
        let base = [
            ("OML_POSTGRES__URL", "postgres://env/db"),
            ("OML_POSTGRES__OWNER_URL", "postgres://owner@env/db"),
        ];
        let load = |extra: &[(&str, &str)]| {
            let env = env_of(&[base.as_slice(), extra].concat());
            Config::from_sources(None, &|k| env.get(k).cloned())
        };
        let cfg = load(&[]).expect("defaults load");
        assert_eq!(cfg.mail, None);
        assert_eq!(cfg.operator_token_dir, PathBuf::from("oml-operator"));
        let cfg = load(&[
            ("OML_MAIL__HOST", "127.0.0.1"),
            ("OML_MAIL__FROM", "oml@example.org"),
        ])
        .expect("loads");
        let relay = cfg.mail.expect("a relay");
        assert_eq!((relay.host.as_str(), relay.port), ("127.0.0.1", 25));
        assert_eq!(relay.from.as_str(), "oml@example.org");
        let cfg = load(&[
            ("OML_MAIL__HOST", "relay.local"),
            ("OML_MAIL__PORT", "2525"),
            ("OML_MAIL__FROM", "oml@example.org"),
            ("OML_OPERATOR__TOKEN_DIR", "/run/oml/operator"),
        ])
        .expect("loads");
        assert_eq!(cfg.mail.expect("a relay").port, 2525);
        assert_eq!(cfg.operator_token_dir, PathBuf::from("/run/oml/operator"));
        for extra in [
            &[("OML_MAIL__HOST", "127.0.0.1")][..],
            &[("OML_MAIL__FROM", "oml@example.org")][..],
            &[("OML_MAIL__PORT", "25")][..],
            &[
                ("OML_MAIL__HOST", "127.0.0.1"),
                ("OML_MAIL__PORT", "0"),
                ("OML_MAIL__FROM", "oml@example.org"),
            ][..],
            &[
                ("OML_MAIL__HOST", "127.0.0.1"),
                ("OML_MAIL__FROM", "not an address"),
            ][..],
        ] {
            assert!(load(extra).is_err(), "{extra:?} stops the start");
        }
    }

    /// `server.shared` is false when unset, read as `true` or `false`, and
    /// anything else stops the start naming the key (ADR-0076 d9).
    #[test]
    fn server_shared_is_false_unless_set_true_and_refuses_any_other_value() {
        let base = [
            ("OML_POSTGRES__URL", "postgres://env/db"),
            ("OML_POSTGRES__OWNER_URL", "postgres://owner@env/db"),
        ];
        let load = |extra: &[(&str, &str)]| {
            let env = env_of(&[base.as_slice(), extra].concat());
            Config::from_sources(None, &|k| env.get(k).cloned())
        };
        assert!(!load(&[]).expect("defaults load").shared);
        assert!(
            load(&[("OML_SERVER__SHARED", "true")])
                .expect("loads")
                .shared
        );
        assert!(
            !load(&[("OML_SERVER__SHARED", "false")])
                .expect("loads")
                .shared
        );
        let refused = load(&[("OML_SERVER__SHARED", "yes")]).expect_err("refused");
        assert!(refused.to_string().contains("server.shared"), "{refused}");
    }

    /// `search.enabled` and `search.default` default to the gate's choice,
    /// read a TOML array or a comma list, and stop the start on an unknown
    /// name or a default outside the set (ADR-0049 d4, d8).
    #[test]
    fn search_settings_default_to_the_gated_pipeline_and_refuse_what_is_not_served() {
        let base = [
            ("OML_POSTGRES__URL", "postgres://env/db"),
            ("OML_POSTGRES__OWNER_URL", "postgres://owner@env/db"),
        ];
        let load = |extra: &[(&str, &str)]| {
            let env = env_of(&[base.as_slice(), extra].concat());
            Config::from_sources(None, &|k| env.get(k).cloned())
        };
        let cfg = load(&[]).expect("defaults load");
        assert_eq!(cfg.search, default_search());
        assert_eq!(cfg.search.default_pipeline(), Pipeline::Bm25Postings);
        assert!(
            cfg.search.serves(Pipeline::Bm25),
            "bm25 stays served: the postings' fallback and comparison"
        );
        assert!(
            !cfg.search.serves(Pipeline::KeywordAll),
            "keyword-all is opt-in"
        );
        assert!(
            !cfg.search.serves(Pipeline::Bm25Trigram),
            "bm25-trigram, which needs pg_trgm, is opt-in"
        );
        let cfg = load(&[
            ("OML_SEARCH__ENABLED", "keyword-all, keyword-any"),
            ("OML_SEARCH__DEFAULT", "keyword-any"),
        ])
        .expect("a comma list loads");
        assert_eq!(
            cfg.search.enabled(),
            [Pipeline::KeywordAll, Pipeline::KeywordAny]
        );
        let file = "[postgres]\nurl = \"postgres://f/db\"\nowner_url = \"postgres://o@f/db\"\n[search]\nenabled = [\"bm25\"]\ndefault = \"bm25\"\n";
        let cfg = Config::from_sources(Some(file), &|_| None).expect("a TOML array loads");
        assert_eq!(cfg.search.enabled(), [Pipeline::Bm25]);
        for (extra, says) in [
            (&[("OML_SEARCH__ENABLED", "hybrid")][..], "hybrid"),
            (
                &[("OML_SEARCH__ENABLED", "keyword-any")][..],
                "search.default bm25",
            ),
            (&[("OML_SEARCH__DEFAULT", "dense")][..], "dense"),
            (&[("OML_SEARCH__ENABLED", " , ")][..], "empty"),
        ] {
            let err = load(extra).expect_err("refused");
            assert!(err.to_string().contains(says), "{err}");
        }
    }

    /// `search.rerank.*` default to the measured choice, floor off, read the
    /// file's floats and booleans as the environment's strings, and stop the
    /// start on a model this build does not pin or a value out of range
    /// (ADR-0053 d2-d6).
    #[test]
    fn rerank_settings_default_to_the_measured_model_with_the_floor_off_and_refuse_the_unknown() {
        let base = [
            ("OML_POSTGRES__URL", "postgres://env/db"),
            ("OML_POSTGRES__OWNER_URL", "postgres://owner@env/db"),
        ];
        let load = |extra: &[(&str, &str)]| {
            let env = env_of(&[base.as_slice(), extra].concat());
            Config::from_sources(None, &|k| env.get(k).cloned())
        };
        let cfg = load(&[]).expect("defaults load");
        assert_eq!(
            cfg.rerank.model_dir, None,
            "no state directory named, none assumed"
        );
        assert_eq!(cfg.rerank.model, oml_rerank::MINILM_L6);
        assert!(!cfg.rerank.fetch, "no network at start unless asked");
        assert_eq!(
            cfg.search.rerank().floor,
            None,
            "the floor is off by default"
        );
        assert!(
            !cfg.search.serves(Pipeline::Bm25Rerank),
            "bm25-rerank is opt-in"
        );
        let file = "[postgres]\nurl = \"postgres://f/db\"\nowner_url = \"postgres://o@f/db\"\n[search]\nenabled = [\"bm25\", \"bm25-rerank\"]\ndefault = \"bm25\"\n[search.rerank]\nmodel = \"ms-marco-MiniLM-L4-v2\"\nmodel_dir = \"/var/lib/oml/l4\"\nfetch = true\ndepth = 10\nfloor = 0.005\nmax_concurrent = 3\ntimeout_ms = 750\n";
        let cfg = Config::from_sources(Some(file), &|_| None).expect("the file loads");
        assert_eq!(cfg.rerank.model, oml_rerank::MINILM_L4);
        assert_eq!(cfg.rerank.model_dir, Some(PathBuf::from("/var/lib/oml/l4")));
        assert!(cfg.rerank.fetch);
        assert_eq!(cfg.rerank.limits.max_concurrent, 3);
        assert_eq!(
            cfg.rerank.limits.timeout,
            std::time::Duration::from_millis(750)
        );
        assert_eq!(cfg.search.rerank().depth, 10);
        assert_eq!(cfg.search.rerank().floor, Some(0.005));
        assert!(cfg.search.needs_reranker());
        let off = load(&[("OML_SEARCH__RERANK__FLOOR", "off")]).expect("off loads");
        assert_eq!(off.search.rerank().floor, None);
        for (extra, says) in [
            (
                &[("OML_SEARCH__RERANK__MODEL", "jina-reranker-v2")][..],
                "jina-reranker-v2",
            ),
            (
                &[("OML_SEARCH__RERANK__DEPTH", "0")][..],
                "search.rerank.depth",
            ),
            (&[("OML_SEARCH__RERANK__DEPTH", "101")][..], "depth"),
            (&[("OML_SEARCH__RERANK__FLOOR", "1.5")][..], "floor"),
            (
                &[("OML_SEARCH__RERANK__FETCH", "yes")][..],
                "search.rerank.fetch",
            ),
            (
                &[("OML_SEARCH__RERANK__TIMEOUT_MS", "0")][..],
                "search.rerank.timeout_ms",
            ),
            (&[("OML_SEARCH__TIMINGS", "yes")][..], "search.timings"),
        ] {
            let err = load(extra).expect_err("refused");
            assert!(err.to_string().contains(says), "{err}");
        }
    }

    /// `search.rerank.model_dir` is absolute: unset, it lies under the
    /// process's state directory (systemd's `STATE_DIRECTORY`, else
    /// `XDG_STATE_HOME/oml`, else `~/.local/state/oml`), never under the
    /// working directory, and a relative value stops the start; the threads
    /// and the token limit default to the measured values and refuse what is
    /// out of range (ADR-0053 d2, d3, d5).
    #[test]
    fn the_model_dir_is_absolute_and_defaults_under_the_state_directory() {
        let base = [
            ("OML_POSTGRES__URL", "postgres://env/db"),
            ("OML_POSTGRES__OWNER_URL", "postgres://owner@env/db"),
        ];
        let load = |extra: &[(&str, &str)]| {
            let env = env_of(&[base.as_slice(), extra].concat());
            Config::from_sources(None, &|k| env.get(k).cloned())
        };
        let under = |extra: &[(&str, &str)]| load(extra).expect("loads").rerank.model_dir;
        let l6 = oml_rerank::MINILM_L6.name;
        assert_eq!(
            under(&[("STATE_DIRECTORY", "/var/lib/oml"), ("HOME", "/home/u")]),
            Some(PathBuf::from(format!("/var/lib/oml/models/{l6}")))
        );
        assert_eq!(
            under(&[("XDG_STATE_HOME", "/x/state"), ("HOME", "/home/u")]),
            Some(PathBuf::from(format!("/x/state/oml/models/{l6}")))
        );
        assert_eq!(
            under(&[("HOME", "/home/u")]),
            Some(PathBuf::from(format!(
                "/home/u/.local/state/oml/models/{l6}"
            )))
        );
        assert_eq!(
            under(&[("HOME", "relative")]),
            None,
            "a relative home is no anchor"
        );
        let err = load(&[("OML_SEARCH__RERANK__MODEL_DIR", "oml-models/l6")])
            .expect_err("a relative model_dir is refused");
        assert!(err.to_string().contains("absolute"), "{err}");

        let cfg = load(&[]).expect("defaults load");
        assert_eq!(cfg.rerank.limits.threads, DEFAULT_RERANK_THREADS);
        assert_eq!(cfg.rerank.limits.max_tokens, DEFAULT_RERANK_MAX_TOKENS);
        let cfg = load(&[
            ("OML_SEARCH__RERANK__THREADS", "4"),
            ("OML_SEARCH__RERANK__MAX_TOKENS", "512"),
        ])
        .expect("loads");
        assert_eq!(cfg.rerank.limits.threads, 4);
        assert_eq!(cfg.rerank.limits.max_tokens, 512);
        for (extra, says) in [
            (
                &[("OML_SEARCH__RERANK__THREADS", "0")][..],
                "search.rerank.threads",
            ),
            (
                &[("OML_SEARCH__RERANK__MAX_TOKENS", "513")][..],
                "search.rerank.max_tokens",
            ),
            (
                &[("OML_SEARCH__RERANK__MAX_TOKENS", "32")][..],
                "search.rerank.max_tokens",
            ),
        ] {
            let err = load(extra).expect_err("refused");
            assert!(err.to_string().contains(says), "{err}");
        }
    }

    /// A configuration serving no reranking pipeline loads no model and
    /// reads no file; one serving `bm25-rerank` with the model absent is
    /// refused naming the file and the remedy, and fetches only when
    /// `search.rerank.fetch` allows it (ADR-0053 d3, d8).
    #[test]
    fn a_reranking_pipeline_without_its_model_stops_the_start_naming_the_file() {
        let dir = std::env::temp_dir().join(format!("oml-rerank-absent-{}", std::process::id()));
        let settings = RerankSettings {
            model_dir: Some(dir.clone()),
            ..RerankSettings::default()
        };
        let plain = default_search();
        assert!(
            load_reranker(&plain, &settings, |_| panic!("no fetch"))
                .expect("nothing to load")
                .is_none()
        );
        let reranking =
            SearchConfig::new(&[Pipeline::Bm25, Pipeline::Bm25Rerank], Pipeline::Bm25).unwrap();
        let err = load_reranker(&reranking, &settings, |_| panic!("fetch is off"))
            .err()
            .expect("refused");
        assert!(err.contains("config.json is missing"), "{err}");
        assert!(err.contains("search.rerank.fetch"), "{err}");
        let fetching = RerankSettings {
            fetch: true,
            ..settings
        };
        let err = load_reranker(&reranking, &fetching, |_| Err("offline".to_owned()))
            .err()
            .expect("refused");
        assert!(err.contains("offline"), "{err}");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A configuration serving no sparse pipeline, the default among them,
    /// loads no sparse model and reads no file, so the lead starts and
    /// serves without the model's files; one serving `sparse` or
    /// `bm25-sparse` with the files absent is refused naming the file and
    /// the remedy, never served by another pipeline (ADR-0052 d16).
    #[test]
    fn a_sparse_pipeline_without_its_model_stops_the_start_and_the_default_needs_none() {
        let dir = std::env::temp_dir().join(format!("oml-sparse-absent-{}", std::process::id()));
        let settings = SparseSettings {
            model_dir: Some(dir.clone()),
            ..SparseSettings::default()
        };
        assert!(
            !default_search().needs_sparse(),
            "the default serves no sparse pipeline"
        );
        assert!(
            load_sparse(&default_search(), &settings, |_| panic!("no fetch"))
                .expect("nothing to load")
                .is_none()
        );
        for pipeline in [
            Pipeline::Sparse,
            Pipeline::Bm25Sparse,
            Pipeline::Bm25SparseRrf,
        ] {
            let sparse =
                SearchConfig::new(&[Pipeline::Bm25Postings, pipeline], Pipeline::Bm25Postings)
                    .unwrap();
            let err = load_sparse(&sparse, &settings, |_| panic!("fetch is off"))
                .err()
                .expect("refused");
            assert!(err.contains("config.json is missing"), "{err}");
            assert!(err.contains("search.sparse.fetch"), "{err}");
            assert_eq!(
                sparse.require_sparse(false),
                Err(oml_app::search::SearchConfigError::NoSparseEncoder(
                    pipeline
                ))
            );
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    /// `search.sparse.*` defaults to no fetch, two threads and the state
    /// directory's model path, and refuses a relative path or a fetch that
    /// is not true or false, naming the key (ADR-0052 d14).
    #[test]
    fn sparse_settings_default_to_no_fetch_and_refuse_a_relative_dir() {
        let base = "[postgres]\nurl = \"postgres://f/db\"\nowner_url = \"postgres://o@f/db\"\n";
        let env = env_of(&[("HOME", "/home/someone")]);
        let cfg = Config::from_sources(Some(base), &|k| env.get(k).cloned()).expect("loads");
        assert!(!cfg.sparse.fetch);
        assert_eq!(cfg.sparse.threads, DEFAULT_SPARSE_THREADS);
        assert_eq!(
            cfg.sparse.model_dir,
            Some(PathBuf::from(
                "/home/someone/.local/state/oml/models/opensearch-neural-sparse-encoding-doc-v3-distill"
            ))
        );
        for (key, value, says) in [
            (
                "OML_SEARCH__SPARSE__MODEL_DIR",
                "models/sparse",
                "search.sparse.model_dir",
            ),
            ("OML_SEARCH__SPARSE__FETCH", "yes", "search.sparse.fetch"),
            ("OML_SEARCH__SPARSE__THREADS", "0", "search.sparse.threads"),
        ] {
            let env = env_of(&[(key, value)]);
            let err =
                Config::from_sources(Some(base), &|k| env.get(k).cloned()).expect_err("refused");
            assert!(err.to_string().contains(says), "{err}");
        }
    }

    #[test]
    fn postgres_url_is_required_and_foreign_kms_refused() {
        assert!(Config::from_sources(None, &|_| None).is_err());
        let env = env_of(&[
            ("OML_POSTGRES__URL", "postgres://env/db"),
            ("OML_POSTGRES__OWNER_URL", "postgres://owner@env/db"),
            ("OML_KMS__ADAPTER", "aws"),
        ]);
        let err = Config::from_sources(None, &|k| env.get(k).cloned())
            .expect_err("a non-file kms adapter is refused in this composition");
        assert!(matches!(err, ConfigError::Invalid(_)), "got: {err:?}");
        assert!(err.to_string().contains("kms.adapter"), "got: {err}");
    }

    #[test]
    fn postgres_owner_url_is_read_from_file_and_from_oml_postgres_owner_url() {
        let file = "[postgres]\nurl = \"postgres://serving@file/db\"\nowner_url = \"postgres://owner@file/db\"\n";
        let cfg = Config::from_sources(Some(file), &|_| None).expect("file config loads");
        assert_eq!(cfg.postgres_owner_url, "postgres://owner@file/db");
        assert_eq!(cfg.postgres_url, "postgres://serving@file/db");
        let env = env_of(&[("OML_POSTGRES__OWNER_URL", "postgres://owner@env/db")]);
        let cfg = Config::from_sources(Some(file), &|k| env.get(k).cloned())
            .expect("env-over-file config loads");
        assert_eq!(cfg.postgres_owner_url, "postgres://owner@env/db");
        let env = env_of(&[
            ("OML_POSTGRES__URL", "postgres://serving@env/db"),
            ("OML_POSTGRES__OWNER_URL", "postgres://owner@env/db"),
        ]);
        let cfg =
            Config::from_sources(None, &|k| env.get(k).cloned()).expect("env-only config loads");
        assert_eq!(cfg.postgres_owner_url, "postgres://owner@env/db");
    }

    #[test]
    fn a_missing_owner_url_refuses_with_postgres_role_split_owner_url_missing() {
        let file = "[postgres]\nurl = \"postgres://serving@file/db\"\n";
        for err in [
            Config::from_sources(Some(file), &|_| None),
            Config::from_sources(None, &|k| {
                (k == "OML_POSTGRES__URL").then(|| "postgres://serving@env/db".to_owned())
            }),
        ]
        .map(|r| r.expect_err("no owner URL is refused (ADR-0034 d5)"))
        {
            assert_eq!(
                err,
                ConfigError::RoleSplit(RoleSplitError {
                    reason: RoleSplitReason::OwnerUrlMissing
                }),
                "got: {err}"
            );
            assert_eq!(err.to_string(), "postgres.role_split: owner_url_missing");
        }
    }

    #[test]
    fn oauth_issuer_is_parsed_as_a_public_origin_and_a_bad_value_is_refused() {
        let base = [
            ("OML_POSTGRES__URL", "postgres://serving@env/db"),
            ("OML_POSTGRES__OWNER_URL", "postgres://owner@env/db"),
        ];
        let cfg = Config::from_sources(None, &|k| env_of(&base).get(k).cloned())
            .expect("a config without oauth.issuer loads");
        assert_eq!(cfg.oauth_issuer, None);
        let file = "[oauth]\nissuer = \"https://oml.example.com\"\n";
        let cfg = Config::from_sources(Some(file), &|k| env_of(&base).get(k).cloned())
            .expect("a public origin loads");
        assert_eq!(
            cfg.oauth_issuer.as_ref().map(Issuer::as_str),
            Some("https://oml.example.com")
        );
        for bad in ["https://oml.example.com/", "http://oml.example.com"] {
            let mut env = env_of(&base);
            env.insert("OML_OAUTH__ISSUER".to_owned(), bad.to_owned());
            let err = Config::from_sources(Some(file), &|k| env.get(k).cloned())
                .expect_err("not a public origin");
            assert!(matches!(err, ConfigError::Invalid(_)), "{bad}: {err:?}");
            assert!(err.to_string().contains("oauth.issuer"), "{err}");
        }
    }

    /// `web.client_secret` is oml-web's identity, at least 32 characters
    /// and never in the configuration's debug form; mutual TLS stops the
    /// start, naming the setting, since no listener here verifies a client
    /// certificate (ADR-0070 d2).
    #[test]
    fn the_web_client_identity_is_a_long_secret_and_mutual_tls_stops_the_start() {
        let base = [
            ("OML_POSTGRES__URL", "postgres://serving@env/db"),
            ("OML_POSTGRES__OWNER_URL", "postgres://owner@env/db"),
        ];
        let cfg = Config::from_sources(None, &|k| env_of(&base).get(k).cloned())
            .expect("no identity loads");
        assert_eq!(cfg.web_client.identity(), "none");
        let secret = "s3cret-s3cret-s3cret-s3cret-s3cret-0";
        let mut env = env_of(&base);
        env.insert("OML_WEB__CLIENT_SECRET".to_owned(), secret.to_owned());
        let cfg = Config::from_sources(None, &|k| env.get(k).cloned()).expect("a secret loads");
        assert_eq!(cfg.web_client.identity(), "secret");
        assert!(
            !format!("{cfg:?}").contains(secret),
            "never in the debug form"
        );
        env.insert("OML_WEB__CLIENT_SECRET".to_owned(), "short".to_owned());
        let err = Config::from_sources(None, &|k| env.get(k).cloned())
            .expect_err("a short secret stops the start");
        assert!(err.to_string().contains("web.client_secret"), "{err}");
        for (set, named) in [
            ("OML_WEB__CLIENT_CA", "web.client_ca"),
            ("OML_WEB__CLIENT_SUBJECT", "web.client_subject"),
        ] {
            let mut env = env_of(&base);
            env.insert(set.to_owned(), "value".to_owned());
            let err = Config::from_sources(None, &|k| env.get(k).cloned())
                .expect_err("mutual TLS stops the start");
            assert!(err.to_string().contains(named), "{err}");
        }
    }

    /// A file under the system temporary directory with `mode`, removed on
    /// drop.
    struct TempSecret(std::path::PathBuf);

    impl TempSecret {
        fn new(name: &str, text: &str, mode: u32) -> Self {
            let path =
                std::env::temp_dir().join(format!("oml-lead-config-{}-{name}", std::process::id()));
            std::fs::write(&path, text).expect("write the secret file");
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt as _;
                std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode))
                    .expect("set the mode");
            }
            #[cfg(not(unix))]
            let _ = mode;
            Self(path)
        }

        fn path(&self) -> &str {
            self.0.to_str().expect("a UTF-8 path")
        }
    }

    impl Drop for TempSecret {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
        }
    }

    const WEB_SECRET: &str = "Zq3vN8xK2mP7rT4wY9bC6dF1gH5jL0sA";
    const WEB_SECRET_OLD: &str = "pR4tW7yZ0cF3hK6mQ9sV2xB5eG8jN1uD";

    /// `web.client_secret_file` names an owner-only file holding the
    /// secret; a file others can read, a secret set both ways, or one of
    /// few distinct characters stops the start, naming the setting and
    /// never the value (ADR-0070 d2, #230).
    #[test]
    fn the_web_client_secret_is_read_from_an_owner_only_file_and_a_weak_one_stops_the_start() {
        let base = [
            ("OML_POSTGRES__URL", "postgres://serving@env/db"),
            ("OML_POSTGRES__OWNER_URL", "postgres://owner@env/db"),
        ];
        let file = TempSecret::new("owner", &format!("{WEB_SECRET}\n"), 0o600);
        let mut env = env_of(&base);
        env.insert(
            "OML_WEB__CLIENT_SECRET_FILE".to_owned(),
            file.path().to_owned(),
        );
        let cfg = Config::from_sources(None, &|k| env.get(k).cloned()).expect("a file loads");
        assert_eq!(cfg.web_client.identity(), "secret");
        env.insert("OML_WEB__CLIENT_SECRET".to_owned(), WEB_SECRET.to_owned());
        let err = Config::from_sources(None, &|k| env.get(k).cloned())
            .expect_err("inline and file together");
        assert!(err.to_string().contains("web.client_secret_file"), "{err}");
        #[cfg(unix)]
        {
            let open = TempSecret::new("open", WEB_SECRET, 0o640);
            let mut env = env_of(&base);
            env.insert(
                "OML_WEB__CLIENT_SECRET_FILE".to_owned(),
                open.path().to_owned(),
            );
            let err = Config::from_sources(None, &|k| env.get(k).cloned())
                .expect_err("a file others can read");
            let shown = err.to_string();
            assert!(
                shown.contains("web.client_secret_file") && shown.contains("640"),
                "{shown}"
            );
            assert!(!shown.contains(WEB_SECRET), "{shown}");
        }
        let mut env = env_of(&base);
        env.insert("OML_WEB__CLIENT_SECRET".to_owned(), "x".repeat(48));
        let err =
            Config::from_sources(None, &|k| env.get(k).cloned()).expect_err("a repetitive secret");
        assert!(err.to_string().contains("web.client_secret"), "{err}");
    }

    /// Rotation without downtime (#230): the lead accepts
    /// `web.client_secret_previous` beside the current secret only with
    /// `web.client_secret_previous_until`, an instant at most seven days
    /// after the start; a previous secret without the current one, equal to
    /// it, or with no bound or a later one stops the start, naming the
    /// setting.
    #[test]
    fn a_previous_web_client_secret_is_accepted_only_with_a_bound_of_at_most_seven_days() {
        let base = [
            ("OML_POSTGRES__URL", "postgres://serving@env/db"),
            ("OML_POSTGRES__OWNER_URL", "postgres://owner@env/db"),
        ];
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("after the epoch")
            .as_micros();
        let now = i64::try_from(now).expect("in range");
        let day = 86_400_000_000_i64;
        let at = |micros: i64| oml_app::domain::valid_time::fixed_width(micros);
        let load = |pairs: &[(&str, String)]| {
            let mut env = env_of(&base);
            for (k, v) in pairs {
                env.insert((*k).to_owned(), v.clone());
            }
            Config::from_sources(None, &|k| env.get(k).cloned())
        };
        let cfg = load(&[
            ("OML_WEB__CLIENT_SECRET", WEB_SECRET.to_owned()),
            ("OML_WEB__CLIENT_SECRET_PREVIOUS", WEB_SECRET_OLD.to_owned()),
            ("OML_WEB__CLIENT_SECRET_PREVIOUS_UNTIL", at(now + day)),
        ])
        .expect("a previous secret for a day");
        assert_eq!(cfg.web_client.identity(), "secret");
        assert!(cfg.web_client.previous_until().is_some());
        assert!(
            !format!("{cfg:?}").contains(WEB_SECRET_OLD),
            "never in the debug form"
        );
        for (pairs, named) in [
            (
                vec![
                    ("OML_WEB__CLIENT_SECRET", WEB_SECRET.to_owned()),
                    ("OML_WEB__CLIENT_SECRET_PREVIOUS", WEB_SECRET_OLD.to_owned()),
                ],
                "web.client_secret_previous_until",
            ),
            (
                vec![
                    ("OML_WEB__CLIENT_SECRET", WEB_SECRET.to_owned()),
                    ("OML_WEB__CLIENT_SECRET_PREVIOUS", WEB_SECRET_OLD.to_owned()),
                    ("OML_WEB__CLIENT_SECRET_PREVIOUS_UNTIL", at(now + 8 * day)),
                ],
                "web.client_secret_previous_until",
            ),
            (
                vec![
                    ("OML_WEB__CLIENT_SECRET", WEB_SECRET.to_owned()),
                    ("OML_WEB__CLIENT_SECRET_PREVIOUS", WEB_SECRET_OLD.to_owned()),
                    (
                        "OML_WEB__CLIENT_SECRET_PREVIOUS_UNTIL",
                        "tomorrow".to_owned(),
                    ),
                ],
                "web.client_secret_previous_until",
            ),
            (
                vec![
                    ("OML_WEB__CLIENT_SECRET_PREVIOUS", WEB_SECRET_OLD.to_owned()),
                    ("OML_WEB__CLIENT_SECRET_PREVIOUS_UNTIL", at(now + day)),
                ],
                "web.client_secret_previous",
            ),
            (
                vec![
                    ("OML_WEB__CLIENT_SECRET", WEB_SECRET.to_owned()),
                    ("OML_WEB__CLIENT_SECRET_PREVIOUS", WEB_SECRET.to_owned()),
                    ("OML_WEB__CLIENT_SECRET_PREVIOUS_UNTIL", at(now + day)),
                ],
                "web.client_secret_previous",
            ),
            (
                vec![
                    ("OML_WEB__CLIENT_SECRET", WEB_SECRET.to_owned()),
                    ("OML_WEB__CLIENT_SECRET_PREVIOUS", "short".to_owned()),
                    ("OML_WEB__CLIENT_SECRET_PREVIOUS_UNTIL", at(now + day)),
                ],
                "web.client_secret_previous",
            ),
            (
                vec![
                    ("OML_WEB__CLIENT_SECRET", WEB_SECRET.to_owned()),
                    ("OML_WEB__CLIENT_SECRET_PREVIOUS_UNTIL", at(now + day)),
                ],
                "web.client_secret_previous_until",
            ),
        ] {
            let err = load(&pairs).expect_err(named);
            assert!(err.to_string().contains(named), "{named}: {err}");
            assert!(!err.to_string().contains(WEB_SECRET_OLD), "{err}");
        }
        // A window already closed at start loads: the gate never accepts
        // the previous secret, and the start warns (main) until it is unset.
        let closed = load(&[
            ("OML_WEB__CLIENT_SECRET", WEB_SECRET.to_owned()),
            ("OML_WEB__CLIENT_SECRET_PREVIOUS", WEB_SECRET_OLD.to_owned()),
            ("OML_WEB__CLIENT_SECRET_PREVIOUS_UNTIL", at(now - day)),
        ])
        .expect("a closed window loads");
        assert_eq!(closed.web_client.previous_until(), Some(now - day));
    }

    /// `web.client_secret` set and empty stops the start naming it: a blank
    /// value is a template that lost its secret, not a choice to run
    /// without `oml-web` (#262).
    #[test]
    fn an_empty_web_client_secret_stops_the_start_naming_it() {
        let mut env = env_of(&[
            ("OML_POSTGRES__URL", "postgres://serving@env/db"),
            ("OML_POSTGRES__OWNER_URL", "postgres://owner@env/db"),
        ]);
        env.insert("OML_WEB__CLIENT_SECRET".to_owned(), String::new());
        let err = Config::from_sources(None, &|k| env.get(k).cloned()).expect_err("empty");
        let shown = err.to_string();
        assert!(
            shown.contains("web.client_secret") && shown.contains("empty"),
            "{shown}"
        );
    }

    /// `web.client_secret_previous_until` is a whole RFC 3339 instant: a
    /// bare date, month or year names a period, not the instant the old
    /// secret stops, and stops the start naming the setting (#262).
    #[test]
    fn a_previous_until_given_as_a_date_month_or_year_stops_the_start() {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("after the epoch")
            .as_micros();
        let tomorrow = oml_app::domain::valid_time::fixed_width(
            i64::try_from(now).expect("in range") + 86_400_000_000,
        );
        for period in [&tomorrow[..10], &tomorrow[..7], &tomorrow[..4]] {
            let mut env = env_of(&[
                ("OML_POSTGRES__URL", "postgres://serving@env/db"),
                ("OML_POSTGRES__OWNER_URL", "postgres://owner@env/db"),
                ("OML_WEB__CLIENT_SECRET", WEB_SECRET),
                ("OML_WEB__CLIENT_SECRET_PREVIOUS", WEB_SECRET_OLD),
            ]);
            env.insert(
                "OML_WEB__CLIENT_SECRET_PREVIOUS_UNTIL".to_owned(),
                period.to_owned(),
            );
            let err = Config::from_sources(None, &|k| env.get(k).cloned()).expect_err(period);
            assert!(
                err.to_string().contains("web.client_secret_previous_until"),
                "{period}: {err}"
            );
        }
    }

    #[test]
    fn a_provider_without_its_secret_stops_the_process() {
        let base = [
            ("OML_POSTGRES__URL", "postgres://serving@env/db"),
            ("OML_POSTGRES__OWNER_URL", "postgres://owner@env/db"),
            ("OML_OAUTH__ISSUER", "https://oml.example.com"),
        ];
        let cfg = Config::from_sources(None, &|k| env_of(&base).get(k).cloned())
            .expect("no provider loads");
        assert!(cfg.web_pages().is_none(), "no provider, no pages");
        for (set, missing) in [
            ("OML_WEB__GOOGLE__CLIENT_ID", "web.google.client_secret"),
            ("OML_WEB__GITHUB__CLIENT_SECRET", "web.github.client_id"),
        ] {
            let mut env = env_of(&base);
            env.insert(set.to_owned(), "value".to_owned());
            let err = Config::from_sources(None, &|k| env.get(k).cloned())
                .expect_err("one value without the other stops the start");
            assert!(err.to_string().contains(missing), "{err}");
        }
        let mut env = env_of(&base);
        env.insert("OML_WEB__GITHUB__CLIENT_ID".to_owned(), "gh-id".to_owned());
        env.insert(
            "OML_WEB__GITHUB__CLIENT_SECRET".to_owned(),
            "gh-s3cret".to_owned(),
        );
        let cfg = Config::from_sources(None, &|k| env.get(k).cloned()).expect("a provider loads");
        assert!(cfg.web_pages().is_some());
        assert!(
            !format!("{cfg:?}").contains("gh-s3cret"),
            "the secret is never printed"
        );
        env.remove("OML_OAUTH__ISSUER");
        let err = Config::from_sources(None, &|k| env.get(k).cloned())
            .expect_err("a provider without oauth.issuer stops the start");
        assert!(err.to_string().contains("oauth.issuer"), "{err}");
    }

    #[test]
    fn trusted_proxies_are_a_toml_array_in_the_file_a_comma_list_in_the_environment_and_a_bad_entry_stops_the_start()
     {
        let base = [
            ("OML_POSTGRES__URL", "postgres://serving@env/db"),
            ("OML_POSTGRES__OWNER_URL", "postgres://owner@env/db"),
        ];
        let cfg = Config::from_sources(None, &|k| env_of(&base).get(k).cloned())
            .expect("no proxies loads");
        assert_eq!(cfg.trusted_proxies, TrustedProxies::default());
        let file = "[server]\ntrusted_proxies = [\"127.0.0.1/32\", \"::1/128\"]\n";
        let cfg = Config::from_sources(Some(file), &|k| env_of(&base).get(k).cloned())
            .expect("a TOML array loads");
        assert_eq!(
            cfg.trusted_proxies,
            TrustedProxies::parse(&["127.0.0.1/32", "::1/128"]).expect("parses")
        );
        let mut env = env_of(&base);
        env.insert(
            "OML_SERVER__TRUSTED_PROXIES".to_owned(),
            "10.0.0.0/8, 192.0.2.1".to_owned(),
        );
        let cfg = Config::from_sources(Some(file), &|k| env.get(k).cloned())
            .expect("the environment's list wins");
        assert_eq!(
            cfg.trusted_proxies,
            TrustedProxies::parse(&["10.0.0.0/8", "192.0.2.1"]).expect("parses")
        );
        env.insert(
            "OML_SERVER__TRUSTED_PROXIES".to_owned(),
            "localhost".to_owned(),
        );
        let err = Config::from_sources(None, &|k| env.get(k).cloned())
            .expect_err("an entry that does not parse");
        assert!(err.to_string().contains("server.trusted_proxies"), "{err}");
    }

    #[test]
    fn metrics_listen_is_unset_by_default_and_a_value_equal_to_listen_or_no_address_stops_the_start()
     {
        let base = [
            ("OML_POSTGRES__URL", "postgres://serving@env/db"),
            ("OML_POSTGRES__OWNER_URL", "postgres://owner@env/db"),
        ];
        let cfg = Config::from_sources(None, &|k| env_of(&base).get(k).cloned())
            .expect("no metrics listener loads");
        assert_eq!(cfg.metrics_listen, None);
        let file = "[server]\nmetrics_listen = \"127.0.0.1:9464\"\n";
        let cfg = Config::from_sources(Some(file), &|k| env_of(&base).get(k).cloned())
            .expect("an address loads");
        assert_eq!(
            cfg.metrics_listen,
            Some("127.0.0.1:9464".parse().expect("an address"))
        );
        for bad in ["127.0.0.1:8080", "localhost:9464", "9464"] {
            let mut env = env_of(&base);
            env.insert("OML_SERVER__METRICS_LISTEN".to_owned(), bad.to_owned());
            let err = Config::from_sources(None, &|k| env.get(k).cloned()).expect_err("refused");
            assert!(
                err.to_string().contains("server.metrics_listen"),
                "{bad}: {err}"
            );
        }
    }

    #[test]
    fn uploads_keep_parts_in_oml_objects_under_1_gib_and_4_gib_by_default_and_refuse_another_scheme()
     {
        let base = [
            ("OML_POSTGRES__URL", "postgres://serving@env/db"),
            ("OML_POSTGRES__OWNER_URL", "postgres://owner@env/db"),
        ];
        let cfg = Config::from_sources(None, &|k| env_of(&base).get(k).cloned())
            .expect("the default loads");
        assert_eq!(cfg.uploads, UploadSettings::default());
        assert_eq!(cfg.uploads.storage_dir, PathBuf::from("oml-objects"));
        assert_eq!(cfg.uploads.max_bytes, 1 << 30);
        assert_eq!(cfg.uploads.tenant_max_bytes, 4 << 30);
        let file = "[storage]\nurl = \"file:///srv/oml/objects\"\n[uploads]\nmax_bytes = 1000\ntenant_max_bytes = 5000\n";
        let cfg = Config::from_sources(Some(file), &|k| env_of(&base).get(k).cloned())
            .expect("a file value loads");
        assert_eq!(cfg.uploads.storage_dir, PathBuf::from("/srv/oml/objects"));
        assert_eq!(
            (cfg.uploads.max_bytes, cfg.uploads.tenant_max_bytes),
            (1000, 5000)
        );
        let mut env = env_of(&base);
        env.insert("OML_STORAGE__URL".to_owned(), "s3://bucket".to_owned());
        let err = Config::from_sources(None, &|k| env.get(k).cloned()).expect_err("refused");
        assert!(err.to_string().contains("storage.url"), "{err}");
        let mut env = env_of(&base);
        env.insert("OML_UPLOADS__MAX_BYTES".to_owned(), "0".to_owned());
        let err = Config::from_sources(None, &|k| env.get(k).cloned()).expect_err("refused");
        assert!(err.to_string().contains("uploads.max_bytes"), "{err}");
    }

    #[test]
    fn brief_max_tokens_is_400_by_default_reads_oml_brief_max_tokens_and_refuses_zero_or_a_non_number()
     {
        let base = [
            ("OML_POSTGRES__URL", "postgres://serving@env/db"),
            ("OML_POSTGRES__OWNER_URL", "postgres://owner@env/db"),
        ];
        let cfg = Config::from_sources(None, &|k| env_of(&base).get(k).cloned())
            .expect("the default loads");
        assert_eq!(cfg.brief_max_tokens, 400);
        let file = "[brief]\nmax_tokens = 900\n";
        let cfg = Config::from_sources(Some(file), &|k| env_of(&base).get(k).cloned())
            .expect("a file value loads");
        assert_eq!(cfg.brief_max_tokens, 900);
        let mut env = env_of(&base);
        env.insert("OML_BRIEF__MAX_TOKENS".to_owned(), "120".to_owned());
        let cfg = Config::from_sources(Some(file), &|k| env.get(k).cloned())
            .expect("the environment wins");
        assert_eq!(cfg.brief_max_tokens, 120);
        for bad in ["0", "many", "-5"] {
            env.insert("OML_BRIEF__MAX_TOKENS".to_owned(), bad.to_owned());
            let err = Config::from_sources(None, &|k| env.get(k).cloned()).expect_err("refused");
            assert!(err.to_string().contains("brief.max_tokens"), "{bad}: {err}");
        }
    }

    /// Every line is one JSON object: `timestamp`, `level`, `target`, then
    /// the event's fields at the top level (ADR-0042 d1).
    #[test]
    fn the_lead_logs_tracing_subscribers_json_with_the_event_fields_at_the_top_level() {
        #[derive(Clone, Default)]
        struct Buf(Arc<std::sync::Mutex<Vec<u8>>>);
        impl std::io::Write for Buf {
            fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
                self.0.lock().expect("unpoisoned").extend_from_slice(b);
                Ok(b.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let buf = Buf::default();
        let sink = buf.clone();
        tracing::subscriber::with_default(log_subscriber(move || sink.clone()), || {
            let span = tracing::info_span!("http_request", oml.request_id = "r1");
            let _entered = span.enter();
            tracing::info!(event = "connection_sweep", tenants = 3_u64);
        });
        let text = String::from_utf8(buf.0.lock().expect("unpoisoned").clone()).expect("UTF-8");
        let line: serde_json::Value = serde_json::from_str(text.trim()).expect("one JSON line");
        assert_eq!(line["event"], "connection_sweep");
        assert_eq!(line["tenants"], 3);
        assert_eq!(line["level"], "INFO");
        assert!(line["target"].is_string());
        let at = line["timestamp"].as_str().expect("a timestamp");
        assert!(at.ends_with('Z') && at.contains('T'), "RFC 3339 UTC: {at}");
        assert!(
            line.get("span").is_none() && line.get("spans").is_none(),
            "{line}"
        );
    }

    #[tokio::test]
    async fn keyring_creates_0600_and_reloads_the_same_key() {
        let dir = std::env::temp_dir().join(format!("oml-keyring-test-{}", std::process::id()));
        let path = dir.join("keyring");
        let _ = std::fs::remove_dir_all(&dir);
        let keyring = FileKeyring::new(path.clone());
        let first = keyring
            .load_or_create()
            .await
            .expect("mints on first start");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = std::fs::metadata(&path)
                .expect("keyring file exists")
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o600, "keyring file is 0600 (ADR-0023 d4)");
        }
        let second = keyring.load_or_create().await.expect("reloads");
        assert_eq!(first.to_bytes(), second.to_bytes());

        // Loosened permissions are refused, not warned about.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644))
                .expect("chmod for the refusal case");
            let err = keyring.load_or_create().await.expect_err("0644 is refused");
            assert!(matches!(err, KeyringError::Permissions(_)), "got: {err:?}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
