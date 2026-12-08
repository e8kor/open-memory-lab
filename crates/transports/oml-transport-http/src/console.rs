//! The ten operations the web console needs that no other operation serves
//! (ADR-0070 d5, "New operations"), each the documented face of a use case
//! the pages already call: the person's keys, the review queue, a person's
//! capacities, a workspace's offers, the end of a session, the personal
//! export and deletion request, and the admin's quota, disable and deletion
//! close. Each takes any credential under the operation's own rules; the
//! person's own acts (#1 for a non-admin, #5, #6, #7) only a session key's,
//! through its capacity credential, so an agent's bearer key cannot list,
//! end, export or delete its person (ADR-0045 d16).

use std::sync::Arc;

use axum::body::Bytes;
use axum::extract::rejection::QueryRejection;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::Response;
use serde::Deserialize;
use serde_json::{Value, json};

use oml_app::app::{ActClaim, ActTicket, Caller, Capacity, OwnKey, OwnKeyShape, WorkspaceOffer};
use oml_app::domain::Role;
use oml_app::domain::name::{Name, Reference};
use oml_app::domain::signup::Quota;
use oml_app::ports::{Clock, ConnectionStore, IdGen, JournalStore, Scanner, Signer, WebStore};
use oml_app::types::{AppError, Bearer, Credential, GrantRecord};

use crate::error::{ApiError, ErrorContext, map_app_error};
use crate::traffic::Rid;
use crate::{
    ApiState, KeyIssueBody, PAGE_LIMIT_DEFAULT, acting, connect_code_json, denial_json,
    expiry_instant, finish, grant_requests, idempotency_key, json_response, key_issued_json,
    optional_reference, page_limit, parse_guardrail_scope, parse_json, parse_role, position_cursor,
    position_cursor_of, reference, retry_chain, session,
};

/// The most workspaces one capacities request names.
const CAPACITY_WORKSPACES_MAX: usize = 50;

/// The most grants a session issuance takes, and the most denials per
/// grant: chosen, not measured (ADR-0096 d1, decided by the operator,
/// 2026-11-24). A bearer admin key keeps no cap.
pub(crate) const SESSION_GRANTS_MAX: usize = 16;

/// `request.validation` naming `field`, `details.reason: too_many`
/// (ADR-0096 d1).
fn too_many(field: String) -> ApiError {
    ApiError::validation(format!(
        "a session issuance takes at most {SESSION_GRANTS_MAX} grants of at most {SESSION_GRANTS_MAX} denials each"
    ))
    .with_details(json!({ "field": field, "reason": "too_many" }))
}

/// A refusal of a person's own act to anything but their session key:
/// `access.verb_ceiling`, `details.reason: session_key_only` (ADR-0070 d5;
/// ADR-0045 d16).
fn session_key_only(caller: &Caller, verb: &'static str) -> ApiError {
    ApiError::new(
        StatusCode::FORBIDDEN,
        "access.verb_ceiling",
        "A person's own acts run only as their session key, so an agent's key never acts as its person (ADR-0045 d16).",
        format!("{verb} runs only as the person's web session key"),
    )
    .with_details(json!({
        "verb": verb,
        "role": caller.key().role.as_str(),
        "reason": "session_key_only",
    }))
}

/// A refusal of a key verb to a session key of another capacity than
/// `web`: `access.verb_ceiling`, `details.reason: session_capacity`. The
/// admin capacity issues no plain key and denies only as the pages do
/// (ADR-0070 d2, d5).
fn session_capacity(caller: &Caller, verb: &'static str) -> ApiError {
    ApiError::new(
        StatusCode::FORBIDDEN,
        "access.verb_ceiling",
        "A session key acts only as the page act it serves (ADR-0070 d2).",
        format!("{verb} runs as a session key only through the person's web capacity"),
    )
    .with_details(json!({
        "verb": verb,
        "role": caller.key().role.as_str(),
        "reason": "session_capacity",
    }))
}

/// The digest an act's `Idempotency-Key` is held to: the path's user and
/// the body's bytes, so the same key on another request is
/// `idempotency.digest_mismatch`.
pub(crate) fn act_digest(user: &str, body: &Bytes) -> String {
    let mut bytes = user.as_bytes().to_vec();
    bytes.push(b'\n');
    bytes.extend_from_slice(body);
    oml_app::domain::Sha256Hash::digest(&bytes).to_prefixed()
}

/// Whether `caller` is a person's `<user>-admin` session key, which issues
/// keys as an admin key does (ADR-0097 d29).
pub(crate) fn is_admin_session(caller: &Caller) -> bool {
    is_admin_session_key(caller)
}

/// Whether `caller` is a person's `<user>-admin` session key (ADR-0083
/// d11).
fn is_admin_session_key(caller: &Caller) -> bool {
    caller.key().credential == Credential::Session
        && caller
            .key()
            .name
            .as_ref()
            .zip(caller.key().session_user.as_ref())
            .is_some_and(|(name, user)| {
                name.as_str() == format!("{}-{}", user.as_str(), Capacity::Admin.suffix())
            })
}

/// A session key other than `<user>-admin` is refused `verb`:
/// `access.verb_ceiling`, `details.reason: session_capacity` (ADR-0096
/// d4).
pub(crate) fn require_admin_session(caller: &Caller, verb: &'static str) -> Result<(), ApiError> {
    if is_admin_session_key(caller) {
        Ok(())
    } else {
        Err(session_capacity(caller, verb))
    }
}

/// Whether `caller` is a person's `<user>-web` session key.
fn is_web_session_key(caller: &Caller) -> bool {
    caller.key().credential == Credential::Session
        && caller.key().user.is_some()
        && caller
            .key()
            .name
            .as_ref()
            .zip(caller.key().session_user.as_ref())
            .is_some_and(|(name, user)| {
                name.as_str() == format!("{}-{}", user.as_str(), Capacity::Web.suffix())
            })
}

fn user_param(user: &str) -> Result<Name, ApiError> {
    Name::parse(user).map_err(|e| {
        ApiError::validation(format!("user {user:?} is not a name: {e}"))
            .with_details(json!({ "field": "user" }))
    })
}

fn grant_json(grant: &GrantRecord) -> Value {
    json!({
        "grant_id": grant.grant.grant_id,
        "workspace_node_id": grant.grant.node,
        "role": grant.grant.role.as_str(),
        "covers": grant.grant.covers.as_str(),
        "create": grant.grant.create,
        "epoch": grant.epoch,
    })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CapacitiesBody {
    capacity: String,
    workspaces: Vec<String>,
    /// The admin's reason, scanned and journalled in each grant's
    /// `admin.act`; required when the grant waits on a second admin person
    /// (ADR-0097 d5, d26).
    #[serde(default)]
    reason: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct QuotaBody {
    #[serde(default, deserialize_with = "present")]
    memories: Option<Option<u64>>,
    #[serde(default, deserialize_with = "present")]
    keys: Option<Option<u64>>,
    #[serde(default, deserialize_with = "present")]
    connections: Option<Option<u64>>,
    #[serde(default, deserialize_with = "present")]
    requests_per_minute: Option<Option<u64>>,
    /// The admin's reason, which a raise that waits on a second admin
    /// person requires (ADR-0097 d15, d26).
    #[serde(default)]
    reason: Option<String>,
}

/// A member sent as `null` is `Some(None)`, the default again; one not
/// sent is `None`, left as it is.
fn present<'de, D>(deserializer: D) -> Result<Option<Option<u64>>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Option::<u64>::deserialize(deserializer).map(Some)
}

/// `POST /v2/web/users/{user}/disable`'s body: empty, since no reason is
/// journalled in this build and a field the server does not keep is
/// refused, never dropped.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DisableBody {
    /// The admin's reason, which disabling another admin person requires
    /// (ADR-0097 d8, d26), and passing keys to a successor too.
    #[serde(default)]
    reason: Option<String>,
    /// The person the disabled person's linked and issued keys pass to,
    /// the acting admin person when absent (ADR-0097, amendment of
    /// 2026-12-05, S3, S9).
    #[serde(default)]
    successor: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CloseBody {
    outcome: String,
    #[serde(default)]
    reason: Option<String>,
    #[serde(default)]
    successor: Option<String>,
}

/// `POST /v2/web/users/{user}/relink-keys`'s body (S2, S9).
#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct RelinkBody {
    #[serde(default)]
    successor: Option<String>,
    #[serde(default)]
    reason: Option<String>,
}

/// `POST /v2/web/users/{user}/enable`'s body (ADR-0097, note of
/// 2026-12-08, E1, E5).
#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct EnableBody {
    #[serde(default)]
    reason: Option<String>,
    /// Whether the keys an earlier re-link passed from the person go back
    /// to them, each holder's by a re-link the person accepts (E5).
    #[serde(default)]
    relink_back: bool,
}

/// A successor's user name off a body, refused naming `successor`.
fn successor_param(successor: Option<&str>) -> Result<Option<Name>, ApiError> {
    successor
        .map(|s| {
            Name::parse(s).map_err(|_| {
                ApiError::validation("successor is a person's user name")
                    .with_details(json!({ "field": "successor", "reason": "successor_unknown" }))
            })
        })
        .transpose()
}

/// `relink`, the act a disable or a standalone re-link took, `null` where
/// no key was covered (S9).
pub(crate) fn relink_json(relink: Option<&oml_app::app::RelinkSummary>) -> Value {
    relink.map_or(Value::Null, |r| {
        json!({
            "act_id": r.act_id,
            "state": r.state.as_str(),
            "successor": r.successor.as_str(),
            "linked": r.linked,
            "issued": r.issued,
            "uncounted": r.uncounted,
        })
    })
}

impl<J, S, C, I, Sc> ApiState<J, S, C, I, Sc>
where
    J: JournalStore + ConnectionStore + WebStore + Clone + 'static,
    S: Signer + 'static,
    C: Clock + 'static,
    I: IdGen + 'static,
    Sc: Scanner + 'static,
{
    /// The caller of this request's credential, whichever presented it.
    pub(crate) async fn console_caller(&self, headers: &HeaderMap) -> Result<Caller, ApiError> {
        self.acting_caller(headers, None).await
    }

    /// [`Self::console_caller`], or the caller of the MCP connection whose
    /// access token presented the request (ADR-0031 d11), so an act `/mcp`
    /// runs claims its `Idempotency-Key` as the ring route does.
    pub(crate) async fn acting_caller(
        &self,
        headers: &HeaderMap,
        connection: Option<&Caller>,
    ) -> Result<Caller, ApiError> {
        let acting = acting(headers, connection)?;
        self.app
            .caller(acting.bearer())
            .await
            .map_err(|e| map_app_error(e, ErrorContext::Write))
    }

    /// Claims this act's `Idempotency-Key` before it acts (http-api.md
    /// idempotency; ADR-0070 d3 layer 4, d5; #233): the outcome recorded
    /// under it, answered as it was with `Idempotency-Replay: true`, or the
    /// claim to act under. A claim another attempt holds is waited on, at
    /// a backing-off pace, and then replayed, so two sends of one form, from
    /// any number of `oml-web` processes, act once and answer alike.
    pub(crate) async fn claim(
        &self,
        caller: &Caller,
        act: &'static str,
        idem: &str,
        digest: &str,
    ) -> Result<Claimed<J, S, C, I, Sc>, ApiError> {
        let claim_id = fresh_claim_id();
        let deadline = tokio::time::Instant::now() + ACT_CLAIM_WAIT;
        let mut pause = ACT_CLAIM_POLL_FIRST;
        loop {
            match self
                .app
                .claim_act(caller, act, idem, digest, claim_id)
                .await
                .map_err(|e| map_app_error(e, ErrorContext::Write))?
            {
                ActClaim::InProgress => {
                    let now = tokio::time::Instant::now();
                    if now >= deadline {
                        return Err(map_app_error(
                            AppError::IdempotencyInProgress,
                            ErrorContext::Write,
                        ));
                    }
                    tokio::time::sleep(pause.min(deadline - now)).await;
                    pause = (pause * 2).min(ACT_CLAIM_POLL_MAX);
                }
                ActClaim::Replay(recorded) => {
                    let status = recorded["status"]
                        .as_u64()
                        .and_then(|s| u16::try_from(s).ok())
                        .and_then(|s| StatusCode::from_u16(s).ok())
                        .unwrap_or(StatusCode::OK);
                    let mut response = json_response(status, &recorded["body"]);
                    response
                        .headers_mut()
                        .insert("idempotency-replay", HeaderValue::from_static("true"));
                    return Ok(Claimed::Replayed(response));
                }
                ActClaim::Act(ticket) => {
                    return Ok(Claimed::Act(ActGuard {
                        app: self.app.clone(),
                        metrics: self.traffic.metrics().clone(),
                        act,
                        ticket: Some(ticket),
                        committing: false,
                    }));
                }
            }
        }
    }
}

/// A claim id no other attempt draws: the process, the wall clock and a
/// counter, digested. Drawn here rather than from the core's id source, so
/// a claim never moves the ids the acts themselves draw.
fn fresh_claim_id() -> uuid::Uuid {
    static DRAWN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = DRAWN.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let seed = format!("{}:{nanos}:{n}", std::process::id());
    let digest = oml_app::domain::Sha256Hash::digest(seed.as_bytes()).0;
    let mut bytes = [0_u8; 16];
    bytes.copy_from_slice(&digest[..16]);
    uuid::Uuid::from_bytes(bytes)
}

/// How long a web console act waits on a claim another attempt under the
/// same `Idempotency-Key` holds before it answers `idempotency.in_progress`:
/// under `oml-web`'s ten-second call timeout, so a second send of one form
/// is answered the first's outcome rather than a timeout (ADR-0070 d5, d8;
/// #233).
pub(crate) const ACT_CLAIM_WAIT: std::time::Duration = std::time::Duration::from_secs(5);

/// The wait's first pause before it claims again; each pause doubles, up to
/// [`ACT_CLAIM_POLL_MAX`], so a five-second wait claims about twenty-five
/// times rather than two hundred.
const ACT_CLAIM_POLL_FIRST: std::time::Duration = std::time::Duration::from_millis(25);

/// The longest pause between two claims of one wait.
const ACT_CLAIM_POLL_MAX: std::time::Duration = std::time::Duration::from_millis(250);

/// What claiming an act's `Idempotency-Key` answered: the recorded
/// outcome, or the claim to act under.
pub(crate) enum Claimed<J, S, C, I, Sc>
where
    J: JournalStore + ConnectionStore + WebStore + Clone + 'static,
    S: Signer + 'static,
    C: Clock + 'static,
    I: IdGen + 'static,
    Sc: Scanner + 'static,
{
    Replayed(Response),
    Act(ActGuard<J, S, C, I, Sc>),
}

/// An act's answer: `answer` to the caller, `kept` recorded for a
/// resubmission to replay, which leaves out what is shown once.
pub(crate) struct Acted {
    pub(crate) status: StatusCode,
    pub(crate) answer: Value,
    pub(crate) kept: Value,
}

impl Acted {
    /// An answer recorded as it is answered.
    pub(crate) fn new(status: StatusCode, body: Value) -> Self {
        Self {
            status,
            kept: body.clone(),
            answer: body,
        }
    }
}

/// `answer` as a resubmission replays it: without a key's value, a connect
/// code's `code`, or the code inside an issued key's `connect_code`, each
/// shown once, so no record holds one (ADR-0031 d7; #127).
pub(crate) fn without_secrets(answer: &Value) -> Value {
    let mut kept = answer.clone();
    if let Some(kept) = kept.as_object_mut() {
        kept.remove("value");
        kept.remove("code");
        if let Some(code) = kept.get_mut("connect_code").and_then(Value::as_object_mut) {
            code.remove("code");
        }
    }
    kept
}

/// How an act failed, which decides what becomes of its claim (#233).
pub(crate) enum ActFailure {
    /// Refused before anything committed: the claim is released, so a
    /// resubmission acts again, as a refused request records nothing.
    Refused(ApiError),
    /// Failed once something may have committed: the claim stays, so a
    /// resubmission answers `idempotency.in_progress` and never acts twice.
    MayHaveCommitted(ApiError),
}

impl ActFailure {
    /// The act's first commit failed: a refusal (`4xx`) wrote nothing, and
    /// any other failure (a lost connection, `5xx`) may have committed.
    pub(crate) fn first(e: ApiError) -> Self {
        if e.status.is_client_error() {
            Self::Refused(e)
        } else {
            Self::MayHaveCommitted(e)
        }
    }

    /// A step after the act's first commit failed: the act stands.
    pub(crate) fn after(e: ApiError) -> Self {
        Self::MayHaveCommitted(e)
    }
}

/// The claim an act holds on its `Idempotency-Key`. [`ActGuard::run`] acts
/// in a task of its own, so a request dropped mid-act (a client timeout, a
/// closed connection) cannot stop the act between its commit and its
/// record: the act records its outcome, and the resubmission waits and
/// replays it. Dropped before the act runs, as a validation refusal's `?`
/// drops it, the guard releases the claim; dropped once the act runs, as a
/// panic drops it, it leaves the claim and counts it unsettled, because
/// the act may have committed (http-api.md idempotency; #233).
pub(crate) struct ActGuard<J, S, C, I, Sc>
where
    J: JournalStore + ConnectionStore + WebStore + Clone + 'static,
    S: Signer + 'static,
    C: Clock + 'static,
    I: IdGen + 'static,
    Sc: Scanner + 'static,
{
    app: std::sync::Arc<oml_app::App<J, S, C, I, Sc>>,
    metrics: std::sync::Arc<crate::traffic::metrics::Metrics>,
    act: &'static str,
    ticket: Option<ActTicket>,
    /// Set once the act starts: from then on nothing releases the claim.
    committing: bool,
}

impl<J, S, C, I, Sc> ActGuard<J, S, C, I, Sc>
where
    J: JournalStore + ConnectionStore + WebStore + Clone + Send + Sync + 'static,
    S: Signer + Send + Sync + 'static,
    C: Clock + Send + Sync + 'static,
    I: IdGen + Send + Sync + 'static,
    Sc: Scanner + Send + Sync + 'static,
{
    /// Runs `act` to its end in a task of its own and answers its outcome:
    /// recorded under the key when it acted, the claim released when it was
    /// refused before anything committed, and the claim left when it failed
    /// after something may have committed. A panic in the act is resumed
    /// here, for the panic guard to answer, and leaves the claim.
    pub(crate) async fn run<F>(mut self, act: F) -> Result<Response, ApiError>
    where
        F: std::future::Future<Output = Result<Acted, ActFailure>> + Send + 'static,
    {
        // The task carries the request's span, its traffic scope (the key,
        // the workspace, the store time and the counters the act observes)
        // and its session, as every task-local the request set (#233).
        let span = tracing::Span::current();
        let scope = crate::traffic::current_scope();
        let session = crate::session::current_session();
        let work = async move {
            self.committing = true;
            match act.await {
                Ok(acted) => Ok(self.settle(&acted).await),
                Err(ActFailure::Refused(e)) => {
                    self.release().await;
                    Err(e)
                }
                Err(ActFailure::MayHaveCommitted(e)) => {
                    self.leave(&format!(
                        "the act failed after it may have committed: {}",
                        e.message
                    ));
                    Err(e)
                }
            }
        };
        // The record and a release run inside the request's scope too, so
        // the request line counts every store call the act made.
        let work =
            crate::traffic::within_scope(scope, crate::session::within_session(session, work));
        let task = tokio::spawn(tracing::Instrument::instrument(work, span));
        match task.await {
            Ok(answered) => answered,
            Err(stopped) if stopped.is_panic() => std::panic::resume_unwind(stopped.into_panic()),
            Err(_) => Err(ApiError::unavailable(
                "the act's task was stopped as the lead shut down",
            )),
        }
    }

    /// Records `acted.kept` under the key and answers `acted.answer`. The
    /// act has committed, so a record that cannot be written still answers
    /// it, and the claim stays.
    async fn settle(&mut self, acted: &Acted) -> Response {
        if let Some(ticket) = self.ticket.take() {
            let claim_id = ticket.claim_id();
            let key_id = ticket.key_id();
            let recorded = self
                .app
                .settle_act(
                    ticket,
                    json!({ "status": acted.status.as_u16(), "body": acted.kept }),
                )
                .await;
            if !matches!(recorded, Ok(true)) {
                let reason = match recorded {
                    Err(e) => e.to_string(),
                    _ => "the claim was no longer held".to_owned(),
                };
                unsettled(&self.metrics, self.act, key_id, claim_id, &reason);
            }
        }
        json_response(acted.status, &acted.answer)
    }

    /// Releases the claim of an act refused before anything committed.
    async fn release(&mut self) {
        if let Some(ticket) = self.ticket.take() {
            let claim_id = ticket.claim_id();
            let key_id = ticket.key_id();
            if let Err(e) = self.app.release_act(ticket).await {
                unsettled(
                    &self.metrics,
                    self.act,
                    key_id,
                    claim_id,
                    &format!("a refused act's claim was not released: {e}"),
                );
            }
        }
    }

    /// Leaves the claim of an act that may have committed, counted.
    fn leave(&mut self, reason: &str) {
        if let Some(ticket) = self.ticket.take() {
            unsettled(
                &self.metrics,
                self.act,
                ticket.key_id(),
                ticket.claim_id(),
                reason,
            );
        }
    }
}

/// Logs and counts a claim left held without a recorded outcome: a
/// resubmission under its key answers `idempotency.in_progress` and acts
/// nothing (#233; operations/runbooks.md, a form that answers in progress).
fn unsettled(
    metrics: &crate::traffic::metrics::Metrics,
    act: &'static str,
    key_id: uuid::Uuid,
    claim_id: uuid::Uuid,
    reason: &str,
) {
    tracing::warn!(
        event = "idempotency_unsettled",
        act,
        key_id = %key_id,
        claim_id = %claim_id,
        reason = %reason,
        "an act's Idempotency-Key claim was left without a recorded outcome; a resubmission under the key answers idempotency.in_progress and acts nothing"
    );
    metrics.idempotency_unsettled();
}

impl<J, S, C, I, Sc> Drop for ActGuard<J, S, C, I, Sc>
where
    J: JournalStore + ConnectionStore + WebStore + Clone + 'static,
    S: Signer + 'static,
    C: Clock + 'static,
    I: IdGen + 'static,
    Sc: Scanner + 'static,
{
    fn drop(&mut self) {
        let Some(ticket) = self.ticket.take() else {
            return;
        };
        if self.committing {
            // The act may have committed: releasing would let a
            // resubmission act twice.
            unsettled(
                &self.metrics,
                self.act,
                ticket.key_id(),
                ticket.claim_id(),
                "the act stopped before its outcome was recorded",
            );
            return;
        }
        // Dropped before the act ran: a validation refusal.
        let app = self.app.clone();
        let metrics = self.metrics.clone();
        let act = self.act;
        let (key_id, claim_id) = (ticket.key_id(), ticket.claim_id());
        let release = async move {
            if let Err(e) = app.release_act(ticket).await {
                unsettled(
                    &metrics,
                    act,
                    key_id,
                    claim_id,
                    &format!("a refused act's claim was not released: {e}"),
                );
            }
        };
        match tokio::runtime::Handle::try_current() {
            Ok(runtime) => {
                runtime.spawn(release);
            }
            Err(_) => unsettled(
                &self.metrics,
                act,
                key_id,
                claim_id,
                "no runtime to release a refused act's claim on",
            ),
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
    // -- #1 GET /v2/keys ------------------------------------------------------

    pub(crate) async fn list_keys(
        State(st): State<Self>,
        rid: Rid,
        query: Result<Query<Vec<(String, String)>>, QueryRejection>,
        headers: HeaderMap,
    ) -> Response {
        let result = match query {
            Ok(Query(params)) => Self::list_keys_inner(&st, &params, &headers).await,
            Err(e) => Err(ApiError::validation(format!(
                "the query string is not this operation's shape: {e}"
            ))),
        };
        finish(&rid, result)
    }

    /// `GET /v2/keys`: the person's own keys for their web session key,
    /// session keys among them (ADR-0045 d9); for the admin key role, the
    /// keys naming `user`, session keys aside (ADR-0045 d13). In name
    /// order, a page at a time, the cursor the last name served.
    async fn list_keys_inner(
        st: &Self,
        params: &[(String, String)],
        headers: &HeaderMap,
    ) -> Result<Response, ApiError> {
        let caller = st.console_caller(headers).await?;
        let (mut limit, mut cursor, mut user) = (PAGE_LIMIT_DEFAULT, None, None);
        let mut seen = std::collections::HashSet::new();
        for (name, value) in params {
            if !seen.insert(name.as_str()) {
                return Err(ApiError::validation(format!(
                    "the query parameter {name} is given more than once"
                )));
            }
            match name.as_str() {
                "limit" => limit = page_limit(value)?,
                "cursor" => cursor = Some(value.clone()),
                "user" => user = Some(user_param(value)?),
                other => {
                    return Err(ApiError::validation(format!(
                        "unknown query parameter {other:?}"
                    )));
                }
            }
        }
        let keys = if caller.key().role == Role::Admin {
            let user = user.ok_or_else(|| {
                ApiError::validation("user is required for the admin key role")
                    .with_details(json!({ "field": "user" }))
            })?;
            st.app.list_keys_of_user(&caller, &user).await
        } else {
            if !is_web_session_key(&caller) {
                return Err(session_key_only(&caller, "list_keys"));
            }
            if user.is_some_and(|u| caller.key().session_user.as_ref() != Some(&u)) {
                // Another person's keys are not this key's to know of.
                return Err(ApiError::not_found());
            }
            st.app.list_own_keys(&caller).await
        };
        let mut keys: Vec<OwnKey> = keys.map_err(|e| map_app_error(e, ErrorContext::Write))?;
        keys.sort_by(|a, b| a.key.name.cmp(&b.key.name));
        let after = cursor
            .map(|c| {
                hex::decode(&c)
                    .ok()
                    .and_then(|b| String::from_utf8(b).ok())
                    .ok_or_else(|| {
                        ApiError::validation("cursor is not a cursor this listing served")
                            .with_details(json!({ "field": "cursor" }))
                    })
            })
            .transpose()?;
        let page: Vec<&OwnKey> = keys
            .iter()
            .filter(|k| {
                after
                    .as_deref()
                    .is_none_or(|a| k.key.name.as_ref().map_or("", Name::as_str) > a)
            })
            .take(limit + 1)
            .collect();
        let more = page.len() > limit;
        let mut items = Vec::with_capacity(limit);
        for k in page.iter().take(limit) {
            let mut grants = Vec::new();
            for g in k.access.iter().flat_map(|a| &a.grants) {
                let path = st
                    .app
                    .workspace_path(&caller, g.grant.node)
                    .await
                    .map_err(|e| map_app_error(e, ErrorContext::Write))?;
                grants.push(json!({
                    "role": g.grant.role.as_str(),
                    "workspace_id": g.grant.node,
                    "path": path,
                    // Read off the grant row already read (ADR-0096 d8).
                    "covers": g.grant.covers.as_str(),
                    "create": g.grant.create,
                }));
            }
            items.push(json!({
                "id": k.key.key_id,
                "name": k.key.name.as_ref().map(Name::as_str),
                "role": k.key.role.as_str(),
                "used_by": k.key.used_by.as_str(),
                "credential": k.key.credential.as_str(),
                "user_root_id": k.key.user,
                "revoked": k.key.revoked_at.is_some(),
                "cut_off": k.cut_off,
                // The key's end date and whether it has come, and its own
                // rate (ADR-0079 d3, d4).
                "expiry": k.key.expiry.as_ref().map(|at| at.as_str()),
                "expired": st.app.key_expired(&k.key),
                "requests_per_minute": k.key.requests_per_minute,
                // A contributor without recall, which the console marks
                // "no recall" (ADR-0093 d3).
                "without_recall": k.without_recall,
                // What the key reads through and the key that issued it,
                // off the key row already read, for the Personal Keys
                // page's binding form (ADR-0085 d7, note of 2026-12-03).
                "binding": k.key.binding.to_json(),
                "issued_by": k.key.issued_by,
                // A key passed to this person from a disabled one, and
                // whether it is paused until rotated (ADR-0097, amendment
                // of 2026-12-05, S8, S9).
                "relinked_from": k.key.relinked.as_ref().map(|r| r.from.as_str()),
                "paused": crate::paused_json(&k.key),
                "grants": grants,
            }));
        }
        let next_cursor = if more {
            page.get(limit - 1)
                .and_then(|k| k.key.name.as_ref())
                .map(|n| hex::encode(n.as_str()))
        } else {
            None
        };
        Ok(json_response(
            StatusCode::OK,
            &json!({ "items": items, "next_cursor": next_cursor }),
        ))
    }

    // -- #2 GET /v2/review/queue ---------------------------------------------

    pub(crate) async fn review_queue(
        State(st): State<Self>,
        rid: Rid,
        headers: HeaderMap,
    ) -> Response {
        finish(&rid, Self::review_queue_inner(&st, &headers).await)
    }

    /// `GET /v2/review/queue`, admin by key role: the held count, the held
    /// instructions, the person's reviewer keys that may approve them and the
    /// oldest per workspace, tenant-wide, by path, and no content
    /// (ADR-0045 d10; ADR-0080 d16, #435).
    async fn review_queue_inner(st: &Self, headers: &HeaderMap) -> Result<Response, ApiError> {
        // A maintenance key reads these counts too (ADR-0097 d18).
        let acting = acting(headers, None)?;
        let caller = st
            .app
            .counts_caller(acting.bearer(), "review_queue")
            .await
            .map_err(|e| map_app_error(e, ErrorContext::Write))?;
        let rows = st
            .app
            .review_queue(&caller)
            .await
            .map_err(|e| map_app_error(e, ErrorContext::Write))?;
        Ok(json_response(
            StatusCode::OK,
            &json!({
                "items": rows.iter().map(|r| json!({
                    "workspace_id": r.depth.workspace_id,
                    "path": r.path,
                    "held": r.depth.held,
                    "held_instructions": r.depth.held_instructions,
                    "person_reviewers": r.person_reviewers,
                    "oldest_at": r.depth.oldest.as_str(),
                })).collect::<Vec<_>>(),
            }),
        ))
    }

    // -- GET /v2/todo/counts, GET /v2/admin/todo/counts ----------------------

    pub(crate) async fn todo_counts(
        State(st): State<Self>,
        rid: Rid,
        query: Result<Query<Vec<(String, String)>>, QueryRejection>,
        headers: HeaderMap,
    ) -> Response {
        let result = match query {
            Ok(Query(params)) => Self::todo_counts_inner(&st, &params, &headers).await,
            Err(e) => Err(ApiError::validation(format!(
                "the query string is not this operation's shape: {e}"
            ))),
        };
        finish(&rid, result)
    }

    /// `GET /v2/todo/counts`: the To do page's counts for a person's web
    /// session key, each the length its group's list would serve the
    /// person's reviewer key, at `workspace` and below or across every
    /// workspace, up to 1,000 with `truncated` past it; no content, no
    /// claim, no name (ADR-0083 d11, d14). Only `review` is built.
    async fn todo_counts_inner(
        st: &Self,
        params: &[(String, String)],
        headers: &HeaderMap,
    ) -> Result<Response, ApiError> {
        let caller = st.console_caller(headers).await?;
        let mut workspace = None;
        let mut seen = std::collections::HashSet::new();
        for (name, value) in params {
            if !seen.insert(name.as_str()) {
                return Err(ApiError::validation(format!(
                    "the query parameter {name} is given more than once"
                )));
            }
            match name.as_str() {
                "workspace" => workspace = Some(reference("workspace", value)?),
                other => {
                    return Err(ApiError::validation(format!(
                        "unknown query parameter {other:?}"
                    )));
                }
            }
        }
        if !is_web_session_key(&caller) {
            return Err(session_key_only(&caller, "todo_counts"));
        }
        let counts = st
            .app
            .todo_counts(Bearer::Session(&caller), workspace.as_ref())
            .await
            .map_err(|e| map_app_error(e, ErrorContext::Write))?;
        Ok(json_response(
            StatusCode::OK,
            &json!({
                "review": counts.review,
                "briefs": counts.briefs,
                "notices": counts.notices,
                "imports": counts.imports,
                "ratify": counts.ratify,
                "withdrawals": counts.withdrawals,
                "unreleased": counts.unreleased,
                "truncated": counts.truncated,
            }),
        ))
    }

    pub(crate) async fn admin_todo_counts(
        State(st): State<Self>,
        rid: Rid,
        query: Result<Query<Vec<(String, String)>>, QueryRejection>,
        headers: HeaderMap,
    ) -> Response {
        let result = match query {
            Ok(Query(params)) if params.is_empty() => {
                Self::admin_todo_counts_inner(&st, &headers).await
            }
            Ok(Query(params)) => Err(ApiError::validation(format!(
                "unknown query parameter {:?}",
                params[0].0
            ))),
            Err(e) => Err(ApiError::validation(format!(
                "the query string is not this operation's shape: {e}"
            ))),
        };
        finish(&rid, result)
    }

    /// `GET /v2/admin/todo/counts`, as a person's `<user>-admin` session key
    /// alone: the administration
    /// To do page's counts; none of its groups is built, so it answers
    /// `{truncated: false}` (ADR-0083 d11, d14).
    async fn admin_todo_counts_inner(st: &Self, headers: &HeaderMap) -> Result<Response, ApiError> {
        let caller = st.console_caller(headers).await?;
        if !is_admin_session_key(&caller) {
            return Err(ApiError::new(
                StatusCode::FORBIDDEN,
                "access.verb_ceiling",
                "A person's own acts run only as their session key, so an agent's key never acts as its person (ADR-0045 d16).",
                "admin_todo_counts runs only as the person's admin session key",
            )
            .with_details(json!({
                "verb": "admin_todo_counts",
                "role": caller.key().role.as_str(),
                "reason": "session_key_only",
            })));
        }
        let counts = st
            .app
            .admin_todo_counts(Bearer::Session(&caller))
            .await
            .map_err(|e| map_app_error(e, ErrorContext::Write))?;
        Ok(json_response(
            StatusCode::OK,
            &json!({
                "alerts": counts.alerts,
                "acts_to_confirm": counts.acts_to_confirm,
                "truncated": counts.truncated,
            }),
        ))
    }

    // -- GET /v2/review/briefs ----------------------------------------------

    pub(crate) async fn brief_proposals(
        State(st): State<Self>,
        rid: Rid,
        query: Result<Query<Vec<(String, String)>>, QueryRejection>,
        headers: HeaderMap,
    ) -> Response {
        let result = match query {
            Ok(Query(params)) => Self::brief_proposals_inner(&st, &params, &headers).await,
            Err(e) => Err(ApiError::validation(format!(
                "the query string is not this operation's shape: {e}"
            ))),
        };
        finish(&rid, result)
    }

    /// `GET /v2/review/briefs` under `<user>-review`: the pending brief
    /// edges its reviewer access may ratify, oldest first, never one it or
    /// its principal proposed; any other caller is `access.verb_ceiling`
    /// (ADR-0096 d7).
    async fn brief_proposals_inner(
        st: &Self,
        params: &[(String, String)],
        headers: &HeaderMap,
    ) -> Result<Response, ApiError> {
        let caller = st.console_caller(headers).await?;
        let (mut workspace, mut cursor) = (None, None);
        let mut seen = std::collections::HashSet::new();
        for (name, value) in params {
            if !seen.insert(name.as_str()) {
                return Err(ApiError::validation(format!(
                    "the query parameter {name} is given more than once"
                )));
            }
            match name.as_str() {
                "workspace" => workspace = Some(reference("workspace", value)?),
                "cursor" => cursor = Some(position_cursor(value)?),
                other => {
                    return Err(ApiError::validation(format!(
                        "unknown query parameter {other:?}"
                    )));
                }
            }
        }
        let page = st
            .app
            .brief_proposals(
                Bearer::Session(&caller),
                workspace.as_ref(),
                cursor,
                PAGE_LIMIT_DEFAULT,
            )
            .await
            .map_err(|e| map_app_error(e, ErrorContext::Write))?;
        Ok(json_response(
            StatusCode::OK,
            &json!({
                "items": page.items.iter().map(|p| json!({
                    "edge_id": p.edge.edge_id,
                    "workspace": {
                        "id": p.edge.workspace_id,
                        "name": p.workspace.as_ref().map(Name::as_str),
                    },
                    "artifact_id": p.edge.artifact_id,
                    "claim_key": p.claim_key,
                    "title": p.title,
                    "proposed_by": {
                        "id": p.edge.proposer_key_id,
                        "name": p.proposer.as_ref().map(Name::as_str),
                    },
                    "same_user": p.same_user,
                    "proposed_at": p.edge.created_at.as_str(),
                })).collect::<Vec<_>>(),
                "next_cursor": page.next.as_ref().map(|(at, id)| position_cursor_of(at, *id)),
            }),
        ))
    }

    // -- #3 POST /v2/web/users/{user}/capacities -----------------------------

    pub(crate) async fn grant_capacities(
        State(st): State<Self>,
        rid: Rid,
        Path(user): Path<String>,
        headers: HeaderMap,
        body: Bytes,
    ) -> Response {
        finish(
            &rid,
            Self::grant_capacities_inner(&st, &user, &headers, &body).await,
        )
    }

    /// `POST /v2/web/users/{user}/capacities`, admin by key role: the
    /// person's `<user>-review` gains reviewer and reader on each workspace,
    /// `<user>-curate`, created at the first designation, gains reader on
    /// each, or for `read` `<user>-web` gains reader on each; every grant a
    /// `grant.issued` (ADR-0045 d10; ADR-0044 d7; ADR-0096, 2026-11-25).
    async fn grant_capacities_inner(
        st: &Self,
        user: &str,
        headers: &HeaderMap,
        body: &Bytes,
    ) -> Result<Response, ApiError> {
        st.require_writes_open()?;
        let caller = Arc::new(st.console_caller(headers).await?);
        let idem = idempotency_key(headers)?;
        let digest = act_digest(user, body);
        let claim = match st.claim(&caller, "web.capacities", &idem, &digest).await? {
            Claimed::Replayed(replayed) => return Ok(replayed),
            Claimed::Act(claim) => claim,
        };
        let user = user_param(user)?;
        let req: CapacitiesBody = parse_json(headers, body)?;
        // `read` gives `<user>-web` reader on each workspace (ADR-0096, the
        // operator's decision of 2026-11-25).
        let capacity = match req.capacity.as_str() {
            "review" => "review",
            "curate" => "curate",
            "read" => "read",
            _ => {
                return Err(ApiError::validation("capacity is review, curate or read")
                    .with_details(json!({ "field": "/capacity" })));
            }
        };
        if req.workspaces.is_empty() || req.workspaces.len() > CAPACITY_WORKSPACES_MAX {
            return Err(ApiError::validation(format!(
                "workspaces names 1 to {CAPACITY_WORKSPACES_MAX} workspaces"
            ))
            .with_details(json!({ "field": "/workspaces" })));
        }
        let workspaces: Vec<Reference> = req
            .workspaces
            .iter()
            .enumerate()
            .map(|(i, w)| reference(&format!("/workspaces/{i}"), w))
            .collect::<Result<_, _>>()?;
        let st = st.clone();
        let reason = req.reason.clone();
        claim
            .run(async move {
                let mut key = None;
                let mut added = Vec::new();
                let reason = reason.as_deref();
                for workspace in workspaces {
                    let granted = retry_chain(|| async {
                        match capacity {
                            "curate" => {
                                st.app
                                    .grant_curation_capacity_with_reason(
                                        &caller,
                                        &user,
                                        workspace.clone(),
                                        reason,
                                    )
                                    .await
                            }
                            "read" => {
                                st.app
                                    .grant_read_capacity_with_reason(
                                        &caller,
                                        &user,
                                        workspace.clone(),
                                        reason,
                                    )
                                    .await
                            }
                            _ => {
                                st.app
                                    .grant_review_capacity_with_reason(
                                        &caller,
                                        &user,
                                        workspace.clone(),
                                        reason,
                                    )
                                    .await
                            }
                        }
                    })
                    .await
                    .map_err(|e| {
                        let e = map_app_error(e, ErrorContext::Write);
                        // A grant refused after an earlier one committed
                        // leaves the earlier one standing.
                        if key.is_none() {
                            ActFailure::first(e)
                        } else {
                            ActFailure::after(e)
                        }
                    })?;
                    added.extend(granted.grants_added);
                    key = Some(granted.key);
                }
                let key = key.ok_or_else(|| ActFailure::Refused(ApiError::not_found()))?;
                Ok(Acted::new(
                    StatusCode::OK,
                    json!({
                        "key": { "id": key.key_id, "name": key.name.as_ref().map(Name::as_str) },
                        "grants_added": added.iter().map(grant_json).collect::<Vec<_>>(),
                        "journal_seq": added.iter().map(|g| g.epoch).max(),
                    }),
                ))
            })
            .await
    }

    // -- #4 GET /v2/workspaces/{workspace}/offers -------------------------------

    pub(crate) async fn workspace_offers(
        State(st): State<Self>,
        rid: Rid,
        Path(workspace): Path<String>,
        headers: HeaderMap,
    ) -> Response {
        finish(
            &rid,
            Self::workspace_offers_inner(&st, &workspace, &headers).await,
        )
    }

    /// `GET /v2/workspaces/{workspace}/offers`: the transitions, the mode
    /// change and the commit the caller's verbs admit on the workspace now,
    /// each judged by the verb's own check, and a commit withheld with the
    /// held rows that stop it, and each act not offered with the refusal its
    /// verb would answer (ADR-0045 d28). A workspace the caller cannot read
    /// is `access.not_found`.
    async fn workspace_offers_inner(
        st: &Self,
        workspace: &str,
        headers: &HeaderMap,
    ) -> Result<Response, ApiError> {
        let acting = acting(headers, None)?;
        let node = reference("workspace", workspace)?;
        let offers = st.offers_json(acting.bearer(), node).await?;
        Ok(json_response(StatusCode::OK, &offers))
    }

    /// The body of `GET /v2/workspaces/{workspace}/offers` for `bearer`, which
    /// the counted tree also serves as its scope's `offers` to the caller it
    /// resolved (#286): the same reads, the same checks, the same body.
    pub(crate) async fn offers_json(
        &self,
        bearer: Bearer<'_>,
        node: Reference,
    ) -> Result<Value, ApiError> {
        // A workspace the caller cannot read is absent, as its read answers
        // it (R3); the offers name nothing of one.
        self.app
            .workspace_info(bearer, Some(node.clone()))
            .await
            .map_err(|e| map_app_error(e, ErrorContext::Write))?;
        let (offers, refusals) = self
            .app
            .workspace_offers_explained_for(bearer, node)
            .await
            .map_err(|e| map_app_error(e, ErrorContext::Write))?;
        // Each act not offered, with the refusal its verb would answer, so
        // a confirmation names it (ADR-0045 d28).
        let refused: Vec<Value> = refusals
            .into_iter()
            .map(|(act, e)| {
                let (op, to) = match act {
                    WorkspaceOffer::Propose(to) => ("propose", to.as_str()),
                    WorkspaceOffer::InProgress => ("mode", "in_progress"),
                    WorkspaceOffer::Commit => ("mode", "standard"),
                    WorkspaceOffer::Ratify { to, .. } => ("ratify", to.as_str()),
                };
                let e = map_app_error(e, ErrorContext::Write);
                json!({ "op": op, "to": to, "code": e.code, "message": e.message })
            })
            .collect();
        let mut transitions = Vec::new();
        let mut mode_change = Value::Null;
        let mut commit_offered = false;
        for offer in &offers.offers {
            match offer {
                WorkspaceOffer::Propose(to) => {
                    transitions.push(json!({ "op": "propose", "to": to.as_str() }));
                }
                WorkspaceOffer::Ratify {
                    transition_id,
                    from,
                    to,
                } => transitions.push(json!({
                    "op": "ratify",
                    "transition_id": transition_id,
                    "from": from.as_str(),
                    "to": to.as_str(),
                })),
                WorkspaceOffer::InProgress => mode_change = json!({ "to": "in_progress" }),
                WorkspaceOffer::Commit => commit_offered = true,
            }
        }
        Ok(json!({
                "workspace_id": offers.workspace_id,
                "status": offers.status.as_str(),
                "mode": if offers.in_progress { "in_progress" } else { "standard" },
                "transitions": transitions,
                "mode_change": mode_change,
                "commit": {
                    "offered": commit_offered,
                    "held": offers.commit_withheld,
                },
                "refused": refused,
        }))
    }

    // -- #5 POST /v2/web/session/end ------------------------------------------

    pub(crate) async fn end_session(
        State(st): State<Self>,
        rid: Rid,
        headers: HeaderMap,
    ) -> Response {
        finish(&rid, Self::end_session_inner(&st, &headers).await)
    }

    /// `POST /v2/web/session/end`: the session the capacity credential
    /// derives from ends, and every credential with it (ADR-0045 d5;
    /// ADR-0070 d2). Only a capacity credential names a session.
    async fn end_session_inner(st: &Self, headers: &HeaderMap) -> Result<Response, ApiError> {
        let Some(session) = session::session_record() else {
            let caller = st.console_caller(headers).await?;
            return Err(session_key_only(&caller, "end_session"));
        };
        st.app
            .web_sign_out(&session)
            .await
            .map_err(|e| map_app_error(e, ErrorContext::Write))?;
        let mut response = Response::new(axum::body::Body::empty());
        *response.status_mut() = StatusCode::NO_CONTENT;
        Ok(response)
    }

    // -- #6 GET /v2/web/export -------------------------------------------------

    pub(crate) async fn export_web_person(
        State(st): State<Self>,
        rid: Rid,
        headers: HeaderMap,
    ) -> Response {
        finish(&rid, Self::export_web_person_inner(&st, &headers).await)
    }

    /// `GET /v2/web/export`: everything the person holds, as a JSON
    /// attachment, for their web session key only (ADR-0068 d6).
    async fn export_web_person_inner(st: &Self, headers: &HeaderMap) -> Result<Response, ApiError> {
        let caller = st.console_caller(headers).await?;
        if !is_web_session_key(&caller) {
            return Err(session_key_only(&caller, "export"));
        }
        let export = st
            .app
            .export_web_person(&caller)
            .await
            .map_err(|e| map_app_error(e, ErrorContext::Write))?;
        let mut response = json_response(StatusCode::OK, &export);
        response.headers_mut().insert(
            header::CONTENT_DISPOSITION,
            HeaderValue::from_static("attachment; filename=\"oml-export.json\""),
        );
        Ok(response)
    }

    // -- #7 POST /v2/web/deletion-requests -------------------------------------

    pub(crate) async fn request_deletion(
        State(st): State<Self>,
        rid: Rid,
        headers: HeaderMap,
    ) -> Response {
        finish(&rid, Self::request_deletion_inner(&st, &headers).await)
    }

    /// `POST /v2/web/deletion-requests`: the person asks for deletion,
    /// journalled as `web.deletion_requested`; it ends nothing and changes
    /// no access. For their web session key only (ADR-0068 d6).
    async fn request_deletion_inner(st: &Self, headers: &HeaderMap) -> Result<Response, ApiError> {
        st.require_writes_open()?;
        let caller = Arc::new(st.console_caller(headers).await?);
        let idem = idempotency_key(headers)?;
        let digest = act_digest("", &Bytes::new());
        let claim = match st
            .claim(&caller, "web.deletion_requested", &idem, &digest)
            .await?
        {
            Claimed::Replayed(replayed) => return Ok(replayed),
            Claimed::Act(claim) => claim,
        };
        if !is_web_session_key(&caller) {
            return Err(session_key_only(&caller, "request_deletion"));
        }
        let st = st.clone();
        claim
            .run(async move {
                let seq = retry_chain(|| st.app.request_web_deletion(&caller))
                    .await
                    .map_err(|e| ActFailure::first(map_app_error(e, ErrorContext::Write)))?;
                let person = st
                    .app
                    .whoami_person(Bearer::Session(&caller), false)
                    .await
                    .map_err(|e| ActFailure::after(map_app_error(e, ErrorContext::Write)))?;
                Ok(Acted::new(
                    StatusCode::OK,
                    json!({
                        "requested_at": person
                            .and_then(|p| p.deletion_requested_at)
                            .map(|t| t.as_str().to_owned()),
                        "journal_seq": seq,
                    }),
                ))
            })
            .await
    }

    // -- #8 POST /v2/web/users/{user}/quota -------------------------------------

    pub(crate) async fn set_quota(
        State(st): State<Self>,
        rid: Rid,
        Path(user): Path<String>,
        headers: HeaderMap,
        body: Bytes,
    ) -> Response {
        finish(
            &rid,
            Self::set_quota_inner(&st, &user, &headers, &body).await,
        )
    }

    /// `POST /v2/web/users/{user}/quota`, admin by key role: each quota
    /// sent is set, `null` returning it to the default, each journalled as
    /// `web.quota_set`; answers the person's row as `GET /v2/web/users`
    /// serves it (ADR-0068 d5).
    async fn set_quota_inner(
        st: &Self,
        user: &str,
        headers: &HeaderMap,
        body: &Bytes,
    ) -> Result<Response, ApiError> {
        st.require_writes_open()?;
        let caller = Arc::new(st.console_caller(headers).await?);
        let idem = idempotency_key(headers)?;
        let digest = act_digest(user, body);
        let claim = match st.claim(&caller, "web.quota_set", &idem, &digest).await? {
            Claimed::Replayed(replayed) => return Ok(replayed),
            Claimed::Act(claim) => claim,
        };
        let user = user_param(user)?;
        let req: QuotaBody = parse_json(headers, body)?;
        let sent: Vec<(Quota, Option<u64>)> = [
            (Quota::Memories, req.memories),
            (Quota::Keys, req.keys),
            (Quota::Connections, req.connections),
            (Quota::RequestsPerMinute, req.requests_per_minute),
        ]
        .into_iter()
        .filter_map(|(q, v)| v.map(|v| (q, v)))
        .collect();
        if sent.is_empty() {
            return Err(ApiError::validation(
                "send at least one of memories, keys, connections and requests_per_minute",
            ));
        }
        let st = st.clone();
        let reason = req.reason;
        claim
            .run(async move {
                let mut acts = Vec::new();
                for (i, (quota, limit)) in sent.into_iter().enumerate() {
                    let act = retry_chain(|| {
                        st.app.set_web_user_quota_with_reason(
                            &caller,
                            &user,
                            quota,
                            limit,
                            reason.as_deref(),
                        )
                    })
                    .await
                    .map_err(|e| {
                        let e = match e {
                            AppError::WebField { message, .. } => ApiError::validation(message)
                                .with_details(json!({ "field": format!("/{}", quota.as_str()) })),
                            e => map_app_error(e, ErrorContext::Write),
                        };
                        // A quota refused after an earlier one was set
                        // leaves the earlier one standing.
                        if i == 0 {
                            ActFailure::first(e)
                        } else {
                            ActFailure::after(e)
                        }
                    })?;
                    acts.push((quota, act));
                }
                let row = st
                    .app
                    .list_web_users(&caller)
                    .await
                    .map_err(|e| ActFailure::after(map_app_error(e, ErrorContext::Write)))?
                    .into_iter()
                    .find(|u| u.user == user)
                    .ok_or_else(|| ActFailure::after(ApiError::not_found()))?;
                // Each member's admin act; a raise that waits on a second
                // admin person makes the answer 202 and names it as
                // `admin_act`, so no caller reads a pending raise as set
                // (ADR-0097 d15, d23; re-review finding client-new-1).
                let mut body = crate::web::emails::user_row_json(&row);
                body["admin_acts"] = json!(
                    acts.iter()
                        .map(|(quota, act)| json!({
                            "quota": quota.as_str(),
                            "act_id": act.act_id,
                            "state": act.state.as_str(),
                        }))
                        .collect::<Vec<_>>()
                );
                let pending = acts.iter().find(|(_, act)| {
                    act.state == oml_app::domain::admin_act::AdminActState::PendingConfirmation
                });
                let status = match pending {
                    Some((_, act)) => {
                        body["admin_act"] =
                            json!({ "act_id": act.act_id, "state": act.state.as_str() });
                        StatusCode::ACCEPTED
                    }
                    None => StatusCode::OK,
                };
                Ok(Acted::new(status, body))
            })
            .await
    }

    // -- #9 POST /v2/web/users/{user}/disable -----------------------------------

    pub(crate) async fn disable_user(
        State(st): State<Self>,
        rid: Rid,
        Path(user): Path<String>,
        headers: HeaderMap,
        body: Bytes,
    ) -> Response {
        finish(
            &rid,
            Self::disable_user_inner(&st, &user, &headers, &body).await,
        )
    }

    /// `POST /v2/web/users/{user}/disable`, admin by key role: a person the
    /// tenant holds who is not an admin is disabled, journalled as
    /// `web.user_disabled`, their sessions end, and each live bearer and
    /// connector key of theirs is denied on `universe` (ADR-0068 d8). A
    /// user no entry holds, or an admin's, is `access.not_found`.
    async fn disable_user_inner(
        st: &Self,
        user: &str,
        headers: &HeaderMap,
        body: &Bytes,
    ) -> Result<Response, ApiError> {
        st.require_writes_open()?;
        let caller = Arc::new(st.console_caller(headers).await?);
        let idem = idempotency_key(headers)?;
        let digest = act_digest(user, body);
        let claim = match st
            .claim(&caller, "web.user_disabled", &idem, &digest)
            .await?
        {
            Claimed::Replayed(replayed) => return Ok(replayed),
            Claimed::Act(claim) => claim,
        };
        let user = user_param(user)?;
        let (reason, successor) = if body.is_empty() {
            (None, None)
        } else {
            let req: DisableBody = parse_json(headers, body)?;
            (req.reason, successor_param(req.successor.as_deref())?)
        };
        let st = st.clone();
        claim
            .run(async move {
                let done = retry_chain(|| {
                    st.app.disable_web_user_relinking(
                        &caller,
                        &user,
                        successor.as_ref(),
                        reason.as_deref(),
                    )
                })
                .await
                .map_err(|e| ActFailure::first(map_app_error(e, ErrorContext::Write)))?;
                Ok(Acted::new(
                    StatusCode::OK,
                    json!({
                        "keys_cut_off": done.keys_cut_off,
                        "journal_seq": done.journal_seq,
                        "relink": relink_json(done.relink.as_ref()),
                    }),
                ))
            })
            .await
    }

    // -- POST /v2/web/users/{user}/enable -----------------------------------------

    pub(crate) async fn enable_user(
        State(st): State<Self>,
        rid: Rid,
        Path(user): Path<String>,
        headers: HeaderMap,
        body: Bytes,
    ) -> Response {
        finish(
            &rid,
            Self::enable_user_inner(&st, &user, &headers, &body).await,
        )
    }

    /// `POST /v2/web/users/{user}/enable {reason, relink_back?}`, admin by
    /// key role: a disabled person who is not an admin signs in again, in
    /// one widening admin act (ADR-0097, note of 2026-12-08, E1 to E5).
    /// Answers the act, 202 while it waits on a second admin person, with
    /// `relink_back`, the re-links back it began.
    async fn enable_user_inner(
        st: &Self,
        user: &str,
        headers: &HeaderMap,
        body: &Bytes,
    ) -> Result<Response, ApiError> {
        st.require_writes_open()?;
        let caller = Arc::new(st.console_caller(headers).await?);
        let idem = idempotency_key(headers)?;
        let digest = act_digest(user, body);
        let claim = match st
            .claim(&caller, "admin.enable_user", &idem, &digest)
            .await?
        {
            Claimed::Replayed(replayed) => return Ok(replayed),
            Claimed::Act(claim) => claim,
        };
        let user = user_param(user)?;
        let req: EnableBody = if body.is_empty() {
            EnableBody::default()
        } else {
            parse_json(headers, body)?
        };
        let st = st.clone();
        claim
            .run(async move {
                let done = retry_chain(|| {
                    st.app
                        .enable_web_user(&caller, &user, req.reason.as_deref(), req.relink_back)
                })
                .await
                .map_err(|e| ActFailure::first(map_app_error(e, ErrorContext::Write)))?;
                let status = if done.state
                    == oml_app::domain::admin_act::AdminActState::PendingConfirmation
                {
                    StatusCode::ACCEPTED
                } else {
                    StatusCode::OK
                };
                Ok(Acted::new(
                    status,
                    json!({
                        "act_id": done.act_id,
                        "state": done.state.as_str(),
                        "journal_seq": done.journal_seq,
                        "relink_back": done
                            .relink_back
                            .iter()
                            .map(|r| relink_json(Some(r)))
                            .collect::<Vec<_>>(),
                        "relink_back_skipped": done
                            .relink_back_skipped
                            .iter()
                            .map(|h| h.as_str())
                            .collect::<Vec<_>>(),
                    }),
                ))
            })
            .await
    }

    // -- POST /v2/web/users/{user}/relink-keys -----------------------------------

    pub(crate) async fn relink_keys(
        State(st): State<Self>,
        rid: Rid,
        Path(user): Path<String>,
        headers: HeaderMap,
        body: Bytes,
    ) -> Response {
        finish(
            &rid,
            Self::relink_keys_inner(&st, &user, &headers, &body).await,
        )
    }

    /// `POST /v2/web/users/{user}/relink-keys {successor?, reason}`, admin
    /// by key role: a disabled person's linked keys, and the agent and
    /// service keys they issued, pass to a successor in one admin act
    /// (ADR-0097, amendment of 2026-12-05, S2, S9). Answers the act as
    /// `relink`, 202 while it waits on a second admin person or the
    /// successor's acceptance.
    async fn relink_keys_inner(
        st: &Self,
        user: &str,
        headers: &HeaderMap,
        body: &Bytes,
    ) -> Result<Response, ApiError> {
        st.require_writes_open()?;
        let caller = Arc::new(st.console_caller(headers).await?);
        let idem = idempotency_key(headers)?;
        let digest = act_digest(user, body);
        let claim = match st
            .claim(&caller, "admin.relink_keys", &idem, &digest)
            .await?
        {
            Claimed::Replayed(replayed) => return Ok(replayed),
            Claimed::Act(claim) => claim,
        };
        let user = user_param(user)?;
        let req: RelinkBody = if body.is_empty() {
            RelinkBody::default()
        } else {
            parse_json(headers, body)?
        };
        let successor = successor_param(req.successor.as_deref())?;
        let st = st.clone();
        claim
            .run(async move {
                let done = retry_chain(|| {
                    st.app
                        .relink_keys(&caller, &user, successor.as_ref(), req.reason.as_deref())
                })
                .await
                .map_err(|e| ActFailure::first(map_app_error(e, ErrorContext::Write)))?;
                let status = if done.state
                    == oml_app::domain::admin_act::AdminActState::PendingConfirmation
                {
                    StatusCode::ACCEPTED
                } else {
                    StatusCode::OK
                };
                Ok(Acted::new(
                    status,
                    json!({ "relink": relink_json(Some(&done)) }),
                ))
            })
            .await
    }

    // -- #10 POST /v2/web/users/{user}/deletion/close ----------------------------

    pub(crate) async fn close_deletion(
        State(st): State<Self>,
        rid: Rid,
        Path(user): Path<String>,
        headers: HeaderMap,
        body: Bytes,
    ) -> Response {
        finish(
            &rid,
            Self::close_deletion_inner(&st, &user, &headers, &body).await,
        )
    }

    /// `POST /v2/web/users/{user}/deletion/close`, admin by key role: a
    /// pending deletion request is closed, the person disabled first, and
    /// journalled as `web.deletion_closed`; a user with no pending request
    /// is `access.not_found` (ADR-0068 d6). `outcome` is `deleted`, the one
    /// close this build makes.
    async fn close_deletion_inner(
        st: &Self,
        user: &str,
        headers: &HeaderMap,
        body: &Bytes,
    ) -> Result<Response, ApiError> {
        st.require_writes_open()?;
        let caller = Arc::new(st.console_caller(headers).await?);
        let idem = idempotency_key(headers)?;
        let digest = act_digest(user, body);
        let claim = match st
            .claim(&caller, "web.deletion_closed", &idem, &digest)
            .await?
        {
            Claimed::Replayed(replayed) => return Ok(replayed),
            Claimed::Act(claim) => claim,
        };
        let user = user_param(user)?;
        let req: CloseBody = parse_json(headers, body)?;
        if req.outcome != "deleted" {
            return Err(ApiError::validation("outcome is deleted")
                .with_details(json!({ "field": "/outcome" })));
        }
        let successor = successor_param(req.successor.as_deref())?;
        let reason = req.reason;
        let st = st.clone();
        claim
            .run(async move {
                let (seq, relink) = retry_chain(|| {
                    st.app.close_web_deletion_relinking(
                        &caller,
                        &user,
                        successor.as_ref(),
                        reason.as_deref(),
                    )
                })
                .await
                .map_err(|e| ActFailure::first(map_app_error(e, ErrorContext::Write)))?;
                Ok(Acted::new(
                    StatusCode::OK,
                    json!({ "journal_seq": seq, "relink": relink_json(relink.as_ref()) }),
                ))
            })
            .await
    }

    // -- d5's unchanged key operations, as a session key -------------------

    /// `POST /v2/keys` as `<user>-web`: the person's own issuance, a
    /// contributor, reader or submitter key named `<user>-<suffix>`, with
    /// grants of the person's choosing inside their root, a default
    /// workspace, a guardrail scope, an expiry and a rate (ADR-0096 d1 to
    /// d3; ADR-0079 d1, d4). At most [`SESSION_GRANTS_MAX`] grants of at
    /// most [`SESSION_GRANTS_MAX`] denials each, else `request.validation`,
    /// `details.reason: too_many`. `user`, `used_by`, `crew`, `label`,
    /// `principal`, `profile` and `tenant` are refused naming the field.
    /// Any other session capacity is `session_capacity` (ADR-0070 d2, d5;
    /// ADR-0045 d9, d16).
    ///
    /// A resubmission under the same `Idempotency-Key` and body replays the
    /// answer without the value or the connect code, which are shown once
    /// (ADR-0070 d3 layer 4, as built).
    pub(crate) async fn issue_key_as_session(
        st: &Self,
        caller: Arc<Caller>,
        req: &KeyIssueBody,
        name: &Name,
        idem: &str,
        body: &Bytes,
    ) -> Result<Response, ApiError> {
        if !is_web_session_key(&caller) {
            return Err(session_capacity(&caller, "issue_key"));
        }
        // An RFC 3339 instant with its offset; the use case refuses one
        // that is not later than now (ADR-0079 d1).
        let expiry = req.expiry.as_deref().map(expiry_instant).transpose()?;
        let digest = act_digest("", body);
        let claim = match st.claim(&caller, "keys.issue", idem, &digest).await? {
            Claimed::Replayed(replayed) => return Ok(replayed),
            Claimed::Act(claim) => claim,
        };
        let set: [(&str, bool); 6] = [
            ("/label", req.label.is_some()),
            ("/principal", req.principal.is_some()),
            ("/used_by", req.used_by.is_some()),
            ("/crew", req.crew.is_some()),
            ("/user", req.user.is_some()),
            ("/profile", req.profile.is_some() || req.tenant.is_some()),
        ];
        if let Some((field, _)) = set.iter().find(|(_, set)| *set) {
            return Err(ApiError::validation(format!(
                "{field} is not the person's own issuance's to set: the server names the key's person and principal"
            ))
            .with_details(json!({ "field": field })));
        }
        // A session request journals a bounded number of grants
        // (ADR-0096 d1, decided by the operator, 2026-11-24).
        if req.grants.len() > SESSION_GRANTS_MAX {
            return Err(too_many("/grants".to_owned()));
        }
        if let Some(i) = req
            .grants
            .iter()
            .position(|g| g.deny.len() > SESSION_GRANTS_MAX)
        {
            return Err(too_many(format!("/grants/{i}/deny")));
        }
        let shape = OwnKeyShape {
            grants: grant_requests(&req.grants)?,
            default_workspace: optional_reference(
                "/default_workspace",
                req.default_workspace.as_deref(),
            )?,
            guardrail_scope: parse_guardrail_scope(req.guardrail_scope.as_deref())?,
            expiry,
            requests_per_minute: req.requests_per_minute,
            create_workspaces: crate::new_workspaces(&req.create_workspaces)?,
        };
        let user = caller
            .key()
            .session_user
            .clone()
            .ok_or_else(ApiError::not_found)?;
        let suffix = name
            .as_str()
            .strip_prefix(&format!("{}-", user.as_str()))
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                ApiError::validation(format!("an issued key is named {}-<name>", user.as_str()))
                    .with_details(json!({ "field": "/name" }))
            })?
            .to_owned();
        let role = parse_role(&req.role)?;
        let connect_code = req.connect_code;
        let st = st.clone();
        claim
            .run(async move {
                let issued = retry_chain(|| {
                    st.app
                        .issue_own_key(&caller, &suffix, role, connect_code, &shape)
                })
                .await
                .map_err(|e| {
                    ActFailure::first(match e {
                        AppError::WebField { field, message } => ApiError::validation(message)
                            .with_details(json!({ "field": format!("/{field}") })),
                        e => map_app_error(e, ErrorContext::Write),
                    })
                })?;
                let answer = key_issued_json(&issued, None);
                let kept = without_secrets(&answer);
                Ok(Acted {
                    status: StatusCode::CREATED,
                    answer,
                    kept,
                })
            })
            .await
    }

    /// `POST /v2/keys/{key}/denials` as a session key: `<user>-web` cuts
    /// off one of the person's own keys on `universe` alone, `<user>-admin`
    /// denies one of the tenant's on any workspace of the tenant, and
    /// neither ever a session key or an admin key (ADR-0070 d5; ADR-0045
    /// d9, d13; ADR-0096 d4).
    ///
    /// A resubmission under the same `Idempotency-Key` and body replays the
    /// answer and cuts nothing off again (ADR-0070 d3 layer 4, as built).
    #[allow(
        clippy::too_many_arguments,
        reason = "one denial request's parts, its reason among them"
    )]
    pub(crate) async fn cut_off_as_session(
        st: &Self,
        caller: Arc<Caller>,
        key: &Reference,
        node: &Reference,
        idem: &str,
        key_id: &str,
        body: &Bytes,
        reason: Option<&str>,
    ) -> Result<Response, ApiError> {
        let capacity_web = is_web_session_key(&caller);
        let reason = reason.map(ToOwned::to_owned);
        if !capacity_web && !is_admin_session_key(&caller) {
            return Err(session_capacity(&caller, "deny_key"));
        }
        let digest = act_digest(key_id, body);
        let claim = match st.claim(&caller, "keys.deny", idem, &digest).await? {
            Claimed::Replayed(replayed) => return Ok(replayed),
            Claimed::Act(claim) => claim,
        };
        if capacity_web && !matches!(node, Reference::Name(n) if n.as_str() == "universe") {
            return Err(ApiError::validation(
                "a person's web session cuts a key off on universe only",
            )
            .with_details(json!({ "field": "/workspace" })));
        }
        let node = node.clone();
        let Reference::Name(key) = key else {
            return Err(
                ApiError::validation("a session key names the key by its name")
                    .with_details(json!({ "field": "key" })),
            );
        };
        let key = key.clone();
        let st = st.clone();
        claim
            .run(async move {
                let denial = retry_chain(|| {
                    st.app
                        .deny_key_on(&caller, &key, node.clone(), reason.as_deref())
                })
                .await
                .map_err(|e| {
                    ActFailure::first(match e {
                        AppError::WebField { field, message } => {
                            ApiError::validation(message).with_details(json!({ "field": field }))
                        }
                        e => map_app_error(e, ErrorContext::Write),
                    })
                })?;
                Ok(Acted::new(StatusCode::CREATED, denial_json(&denial)))
            })
            .await
    }

    /// `POST /v2/keys/{key}/connect-codes` as `<user>-web`: a fresh code
    /// for one of the person's own connector keys, at the default lifetime;
    /// another person's key is `access.not_found` (ADR-0070 d5; ADR-0045
    /// d9).
    ///
    /// A resubmission under the same `Idempotency-Key` and body replays the
    /// answer without the code, which is shown once, and mints none (ADR-0070
    /// d3 layer 4, as built).
    pub(crate) async fn connect_code_as_session(
        st: &Self,
        caller: Arc<Caller>,
        key: &Reference,
        ttl_seconds: Option<i64>,
        idem: &str,
        key_id: &str,
        body: &Bytes,
    ) -> Result<Response, ApiError> {
        if !is_web_session_key(&caller) {
            return Err(session_capacity(&caller, "mint_connect_code"));
        }
        let digest = act_digest(key_id, body);
        let claim = match st
            .claim(&caller, "keys.connect_code", idem, &digest)
            .await?
        {
            Claimed::Replayed(replayed) => return Ok(replayed),
            Claimed::Act(claim) => claim,
        };
        if ttl_seconds.is_some() {
            return Err(
                ApiError::validation("a person's connect code lives the default lifetime")
                    .with_details(json!({ "field": "/ttl_seconds" })),
            );
        }
        let Reference::Name(key) = key else {
            return Err(
                ApiError::validation("a session key names the key by its name")
                    .with_details(json!({ "field": "key" })),
            );
        };
        let key = key.clone();
        let st = st.clone();
        claim
            .run(async move {
                let code = retry_chain(|| st.app.mint_own_connect_code(&caller, &key))
                    .await
                    .map_err(|e| ActFailure::first(map_app_error(e, ErrorContext::Write)))?;
                let answer = connect_code_json(&code);
                let kept = without_secrets(&answer);
                Ok(Acted {
                    status: StatusCode::CREATED,
                    answer,
                    kept,
                })
            })
            .await
    }
}
