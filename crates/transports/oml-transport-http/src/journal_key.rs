//! The journal key's pre-flight and status routes (ADR-0002 d7i, d7j; the
//! note of 2026-12-06 on ADR-0097 answer 13): `POST
//! /v2/operator/journal-key/verify {rotation?, full}`, `GET
//! /v2/operator/journal-key/verify/{run_id}` and `GET
//! /v2/operator/journal-key`, which `oml doctor --journal-key`, run as root on
//! the host, calls with the deployment token the lead wrote at its start.
//!
//! A run verifies every tenant's chain from its checkpoint to its head under
//! the key in force, and writes each verified tenant's checkpoint; it seals
//! nothing on any chain, journals nothing, and runs while writes are closed.
//! A run that finds an event that does not verify closes writes through the
//! one writes-open state, with the detail `chain_unverified` (d7j), at the
//! moment it finds it, before it checks the next tenant (the note of
//! 2026-12-08 on ADR-0002, J2). The
//! answers carry counts only: tenant ids go to the lead's log alone.

use std::collections::VecDeque;
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::Response;
use oml_app::ed25519_dalek::{Signature, VerifyingKey};
use serde::Deserialize;
use serde_json::{Value, json};
use uuid::Uuid;

use oml_app::ports::{Clock, ConnectionStore, IdGen, JournalStore, Scanner, Signer, WebStore};

use crate::error::ApiError;
use crate::operator::OPERATOR_TOKEN_HEADER;
use crate::traffic::Rid;
use crate::{ApiState, finish, json_response, parse_json};

/// How long after a `full` run starts the next is refused
/// `journal.verify_rate_limited`: one an hour per process, a placeholder
/// (ADR-0002 d7i).
pub const FULL_RUN_INTERVAL: Duration = Duration::from_secs(3600);

/// How many finished runs the lead answers `GET .../verify/{run_id}` for.
const RUNS_KEPT: usize = 16;

/// The detail a run that found an event that does not verify closes writes
/// with (ADR-0002 d7j).
pub const CHAIN_UNVERIFIED: &str = "chain_unverified";

/// The deployment token of this process's start (the note of 2026-12-06 on
/// ADR-0097 answer 13), held as its SHA-256 digest only.
#[derive(Debug, Default)]
pub struct DeploymentToken {
    digest: Option<Vec<u8>>,
    /// The start could not write it: `/readyz` says `failed`, which doctor
    /// names `operator.deployment_token_unwritten`.
    failed: bool,
}

impl DeploymentToken {
    /// The token `token`.
    #[must_use]
    pub fn new(token: &str) -> Self {
        Self {
            digest: Some(digest(token)),
            failed: false,
        }
    }

    /// No token, because the start could not write it.
    #[must_use]
    pub fn failed() -> Self {
        Self {
            digest: None,
            failed: true,
        }
    }

    /// What `/readyz` says of it: `written`, `none` (a composition that
    /// writes none), or `failed`.
    #[must_use]
    pub fn state(&self) -> &'static str {
        if self.failed {
            "failed"
        } else if self.digest.is_some() {
            "written"
        } else {
            "none"
        }
    }

    /// Whether `token` is this start's deployment token.
    #[must_use]
    pub fn admits(&self, token: &str) -> bool {
        self.digest.as_ref().is_some_and(|d| *d == digest(token))
    }
}

fn digest(token: &str) -> Vec<u8> {
    ring::digest::digest(&ring::digest::SHA256, token.as_bytes())
        .as_ref()
        .to_vec()
}

/// What a pre-flight checks before the restart (ADR-0002 d7i): the two
/// settings the restart will read, and the new key they name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RotationCheck {
    pub new_public_key: VerifyingKey,
    pub previous_public_key: VerifyingKey,
    pub previous_key_cross_sig: Signature,
}

/// One run's request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RunRequest {
    pub rotation: Option<RotationCheck>,
    /// Ignore every checkpoint and verify each chain from seq 1.
    pub full: bool,
}

/// A run's counts as it goes: the chains it will verify, those verified,
/// the events verified, and the rows above a break it could not delete
/// (the note of 2026-12-08 on ADR-0002, J3).
#[derive(Debug, Default)]
pub struct RunProgress {
    pub total: AtomicU64,
    pub verified: AtomicU64,
    pub events: AtomicU64,
    pub invalidate_failed: AtomicU64,
}

/// How a run ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RunOutcome {
    Passed,
    /// `detail` names why; `break_found` when a chain holds an event that
    /// does not verify, which closes writes (d7j).
    Failed {
        detail: String,
        break_found: bool,
    },
}

/// The verification the lead composes: the routes own the runs, the
/// deployment token and the writes-open state; the verifier reads and
/// checks the chains.
pub trait JournalVerifier: Send + Sync {
    /// The key and the chains as the start found them, and the start's
    /// checkpoint counts: `{key_id, public_key, chains: {current,
    /// rotated_at_start, refused}, checkpoints}`.
    fn status(&self) -> Value;

    /// One run over every tenant's chain, counting into `progress`, and
    /// calling `on_break` the moment a chain is found failing, before the
    /// next tenant's check, which closes writes (ADR-0002 d7j; the note of
    /// 2026-12-08, J2).
    fn run<'a>(
        &'a self,
        request: RunRequest,
        progress: Arc<RunProgress>,
        on_break: Arc<dyn Fn() + Send + Sync>,
    ) -> Pin<Box<dyn Future<Output = RunOutcome> + Send + 'a>>;
}

/// One run as the routes answer it.
#[derive(Debug)]
struct Run {
    id: Uuid,
    full: bool,
    rotation: bool,
    progress: Arc<RunProgress>,
    outcome: Mutex<Option<RunOutcome>>,
}

impl Run {
    fn json(&self) -> Value {
        let outcome = self.outcome.lock().ok().and_then(|o| o.clone());
        let (state, detail) = match &outcome {
            None => ("running", Value::Null),
            Some(RunOutcome::Passed) => ("passed", Value::Null),
            Some(RunOutcome::Failed { detail, .. }) => ("failed", json!(detail)),
        };
        json!({
            "run_id": self.id.to_string(),
            "state": state,
            "full": self.full,
            "rotation": self.rotation,
            "chains": {
                "total": self.progress.total.load(Ordering::SeqCst),
                "verified": self.progress.verified.load(Ordering::SeqCst),
            },
            "events_verified": self.progress.events.load(Ordering::SeqCst),
            "checkpoint_invalidate_failed": self.progress.invalidate_failed.load(Ordering::SeqCst),
            "detail": detail,
        })
    }

    fn running(&self) -> bool {
        self.outcome.lock().map(|o| o.is_none()).unwrap_or(false)
    }
}

/// The runs of this process, the last full run's start, and why a run
/// closed writes.
#[derive(Default)]
pub struct JournalKeyRuns {
    verifier: Option<Arc<dyn JournalVerifier>>,
    runs: Mutex<VecDeque<Arc<Run>>>,
    last_full: Mutex<Option<Instant>>,
}

impl JournalKeyRuns {
    /// The runs over `verifier`.
    #[must_use]
    pub fn new(verifier: Arc<dyn JournalVerifier>) -> Self {
        Self {
            verifier: Some(verifier),
            ..Self::default()
        }
    }
}

/// The body of the verify route.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct VerifyBody {
    #[serde(default)]
    rotation: Option<RotationBody>,
    #[serde(default)]
    full: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RotationBody {
    new_public_key: String,
    previous_public_key: String,
    previous_key_cross_sig: String,
}

fn public_key(field: &str, hex_text: &str) -> Result<VerifyingKey, ApiError> {
    let bad = || {
        ApiError::validation(format!(
            "{field} is not 64 hex characters naming an Ed25519 key"
        ))
        .with_details(json!({ "field": format!("/rotation/{field}") }))
    };
    let bytes: [u8; 32] = hex_bytes(hex_text)
        .and_then(|b| b.try_into().ok())
        .ok_or_else(bad)?;
    VerifyingKey::from_bytes(&bytes).map_err(|_| bad())
}

fn hex_bytes(text: &str) -> Option<Vec<u8>> {
    let text = text.trim();
    if !text.len().is_multiple_of(2) || !text.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    (0..text.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&text[i..i + 2], 16).ok())
        .collect()
}

impl RotationBody {
    fn check(&self) -> Result<RotationCheck, ApiError> {
        let sig: [u8; 64] = hex_bytes(&self.previous_key_cross_sig)
            .and_then(|b| b.try_into().ok())
            .ok_or_else(|| {
                ApiError::validation("previous_key_cross_sig is not 128 hex characters")
                    .with_details(json!({ "field": "/rotation/previous_key_cross_sig" }))
            })?;
        Ok(RotationCheck {
            new_public_key: public_key("new_public_key", &self.new_public_key)?,
            previous_public_key: public_key("previous_public_key", &self.previous_public_key)?,
            previous_key_cross_sig: Signature::from_bytes(&sig),
        })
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
    /// The deployment token, alone (the note of 2026-12-06 on ADR-0097
    /// answer 13): a request that sends any key, or a tenant's operator
    /// token, is `access.verb_ceiling` `deployment_token_only`; no token is
    /// `auth.missing`; a start that wrote none admits no caller
    /// (`auth.invalid` `deployment_token_unwritten`); any other token is
    /// `auth.invalid` `operator_token`.
    fn deployment_caller(&self, headers: &HeaderMap) -> Result<(), ApiError> {
        let ceiling = || {
            ApiError::new(
                StatusCode::FORBIDDEN,
                "access.verb_ceiling",
                "The journal key's pre-flight acts on every tenant's chain, so no tenant's key or token reaches it (ADR-0002 d7i).",
                "the journal-key routes take the deployment's operator token alone, never a key or a tenant's operator token",
            )
            .with_details(json!({ "reason": "deployment_token_only" }))
        };
        if headers.contains_key(header::AUTHORIZATION) {
            return Err(ceiling());
        }
        let token = headers
            .get(OPERATOR_TOKEN_HEADER)
            .ok_or_else(ApiError::auth_missing)?
            .to_str()
            .map_err(|_| ApiError::auth_invalid("operator_token"))?
            .trim();
        if self.deployment.admits(token) {
            return Ok(());
        }
        if self.operator.admits_any(token) {
            return Err(ceiling());
        }
        if self.deployment.state() != "written" {
            return Err(ApiError::auth_invalid("deployment_token_unwritten"));
        }
        Err(ApiError::auth_invalid("operator_token"))
    }

    /// `POST /v2/operator/journal-key/verify {rotation?, full}` (ADR-0002
    /// d7i): starts one run and answers 202 `{run_id}`. A run already
    /// running is `journal.verify_running` (409, retryable); a `full` run
    /// within the hour of the last is `journal.verify_rate_limited` (429,
    /// `Retry-After`).
    pub(crate) async fn journal_key_verify_route(
        State(st): State<Self>,
        rid: Rid,
        headers: HeaderMap,
        body: Bytes,
    ) -> Response {
        let inner = async {
            st.deployment_caller(&headers)?;
            let sent: VerifyBody = if body.is_empty() {
                VerifyBody {
                    rotation: None,
                    full: false,
                }
            } else {
                parse_json(&headers, &body)?
            };
            let rotation = sent
                .rotation
                .as_ref()
                .map(RotationBody::check)
                .transpose()?;
            let Some(verifier) = st.journal_runs.verifier.clone() else {
                return Err(ApiError::unavailable("journal_verifier_unconfigured"));
            };
            let run = {
                let mut runs = st
                    .journal_runs
                    .runs
                    .lock()
                    .map_err(|_| ApiError::internal("the run list is poisoned"))?;
                if runs.iter().any(|r| r.running()) {
                    return Err(ApiError::new(
                        StatusCode::CONFLICT,
                        "journal.verify_running",
                        "One journal verification runs at a time per deployment (ADR-0002 d7i).",
                        "a journal verification is already running; poll it, then ask again",
                    )
                    .retryable());
                }
                if sent.full {
                    let mut last = st
                        .journal_runs
                        .last_full
                        .lock()
                        .map_err(|_| ApiError::internal("the run list is poisoned"))?;
                    if let Some(at) = *last {
                        let since = at.elapsed();
                        if since < FULL_RUN_INTERVAL {
                            let wait = (FULL_RUN_INTERVAL - since).as_secs().max(1);
                            return Err(ApiError::new(
                                StatusCode::TOO_MANY_REQUESTS,
                                "journal.verify_rate_limited",
                                "A full journal verification runs at most once an hour per process (ADR-0002 d7i).",
                                format!("a full journal verification ran within the hour; ask again in {wait} s"),
                            )
                            .retry_after(wait));
                        }
                    }
                    *last = Some(Instant::now());
                }
                let mut raw = [0_u8; 16];
                getrandom::getrandom(&mut raw)
                    .map_err(|e| ApiError::internal(format!("random run id: {e}")))?;
                let run = Arc::new(Run {
                    id: uuid::Builder::from_random_bytes(raw).into_uuid(),
                    full: sent.full,
                    rotation: rotation.is_some(),
                    progress: Arc::default(),
                    outcome: Mutex::new(None),
                });
                runs.push_back(Arc::clone(&run));
                while runs.len() > RUNS_KEPT {
                    runs.pop_front();
                }
                run
            };
            let request = RunRequest {
                rotation,
                full: sent.full,
            };
            let task_run = Arc::clone(&run);
            // Writes close once, at the first break the run finds (J2).
            let on_break: Arc<dyn Fn() + Send + Sync> = {
                let state = st.clone();
                let closed = AtomicBool::new(false);
                Arc::new(move || {
                    if !closed.swap(true, Ordering::SeqCst) {
                        state.close_writes_chain_unverified();
                    }
                })
            };
            tokio::spawn(async move {
                let outcome = verifier
                    .run(
                        request,
                        Arc::clone(&task_run.progress),
                        Arc::clone(&on_break),
                    )
                    .await;
                if let RunOutcome::Failed {
                    break_found: true, ..
                } = &outcome
                {
                    on_break();
                }
                if let Ok(mut slot) = task_run.outcome.lock() {
                    *slot = Some(outcome);
                }
            });
            Ok(json_response(
                StatusCode::ACCEPTED,
                &json!({ "run_id": run.id.to_string() }),
            ))
        };
        finish(&rid, inner.await)
    }

    /// The run found an event that does not verify: writes close through
    /// the one writes-open state, with the detail `chain_unverified`, so the
    /// lead never signs on top of a chain it knows fails (ADR-0002 d7j);
    /// they reopen only at a start whose check passes.
    fn close_writes_chain_unverified(&self) {
        self.app.close_writes(oml_app::app::WritesClosed {
            cause: oml_app::app::WritesClosedCause::ForkCheckFailed,
            detail: Some(CHAIN_UNVERIFIED),
        });
        tracing::error!(
            event = "journal_chain_unverified",
            "WRITES CLOSED — a journal verification found an event that does not verify; doctor names journal.chain_unverified, and writes reopen only at a start whose check passes (ADR-0002 d7j)"
        );
    }

    /// `GET /v2/operator/journal-key/verify/{run_id}` (ADR-0002 d7i):
    /// `{state: running | passed | failed, chains: {total, verified},
    /// events_verified, detail}`.
    pub(crate) async fn journal_key_run_route(
        State(st): State<Self>,
        rid: Rid,
        Path(run_id): Path<String>,
        headers: HeaderMap,
    ) -> Response {
        let inner = async {
            st.deployment_caller(&headers)?;
            let id = Uuid::parse_str(&run_id).map_err(|_| ApiError::not_found())?;
            let runs = st
                .journal_runs
                .runs
                .lock()
                .map_err(|_| ApiError::internal("the run list is poisoned"))?;
            let run = runs
                .iter()
                .find(|r| r.id == id)
                .ok_or_else(ApiError::not_found)?;
            Ok(json_response(StatusCode::OK, &run.json()))
        };
        finish(&rid, inner.await)
    }

    /// `GET /v2/operator/journal-key` (ADR-0002 d7i): `{key_id,
    /// public_key, writes_open, chains: {current, rotated_at_start,
    /// refused}, detail}`, with the start's checkpoint counts and the last
    /// run, for doctor's journal lines.
    pub(crate) async fn journal_key_status_route(
        State(st): State<Self>,
        rid: Rid,
        headers: HeaderMap,
    ) -> Response {
        let inner = async {
            st.deployment_caller(&headers)?;
            let Some(verifier) = st.journal_runs.verifier.as_ref() else {
                return Err(ApiError::unavailable("journal_verifier_unconfigured"));
            };
            let mut body = verifier.status();
            let closed = st.app.writes_closed();
            let writes_open = closed.is_none();
            let detail = closed
                .and_then(|c| c.detail)
                .map_or(Value::Null, |d| json!(d));
            let last_run = st
                .journal_runs
                .runs
                .lock()
                .ok()
                .and_then(|runs| runs.back().map(|r| r.json()))
                .unwrap_or(Value::Null);
            if let Some(object) = body.as_object_mut() {
                object.insert("writes_open".to_owned(), json!(writes_open));
                object.insert("detail".to_owned(), detail);
                object.insert("last_run".to_owned(), last_run);
            }
            Ok(json_response(StatusCode::OK, &body))
        };
        finish(&rid, inner.await)
    }
}
