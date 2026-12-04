//! Workspace releases over HTTP (ADR-0085 d12; D3): `POST|GET
//! /v2/workspaces/{workspace}/releases`, `GET .../releases/{release}` by id
//! or label, and `POST .../releases/{release}/ratify|withdraw|acknowledge`.
//! A candidate is addressed by its id until it is published.

use std::collections::HashMap;
use std::sync::Arc;

use axum::body::Bytes;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use serde::Deserialize;
use serde_json::{Value, json};
use uuid::Uuid;

use oml_app::app::{Caller, ReleaseView};
use oml_app::domain::EventTime;
use oml_app::domain::release::{ReleaseRecord, ReleaseState};
use oml_app::ports::{Clock, ConnectionStore, IdGen, JournalStore, Scanner, Signer, WebStore};

use crate::console;
use crate::error::{ApiError, ErrorContext, map_app_error};
use crate::traffic::Rid;
use crate::{
    Acting, ApiState, acting, finish, idempotency_key, json_response, parse_json, reference,
    retry_chain,
};

/// openapi.yaml `ReleaseRatifyRequest`, closed.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RatifyBody {
    label: String,
}

/// openapi.yaml `GateOverrideRequest`, closed: the reason and the one
/// case or finding the override waives (ADR-0086 d6).
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct OverrideBody {
    reason: String,
    case: Option<String>,
    finding: Option<String>,
}

/// openapi.yaml `RestoreRequest`, closed.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RestoreBody {
    to: String,
}

/// The notes of a release read (openapi.yaml `ReleaseNotes`): never a
/// reviewer's name (ADR-0077 d2).
fn notes_json(n: &oml_app::app::ReleaseNotes, gates: &Value) -> Value {
    json!({
        "baseline": n.baseline.as_ref().map(|(id, label)| json!({ "release_id": id, "label": label })),
        "last_cut": n.last_cut,
        "tests": gates["tests"],
        "impact": gates["impact"],
        "items": n.items.iter().map(|i| json!({
            "workspace_id": i.item.workspace_id,
            "claim_key": i.item.claim_key,
            "kind": i.item.kind.as_str(),
            "change": i.item.change.as_str(),
            "artifact_id": i.item.memory_id,
            "version": i.item.version,
            "from_version": i.item.from_version,
            "breaking": i.item.breaking,
            "reviewer": i.reviewer.map(|u| u.as_str()),
            "same_user": i.same_user,
            "diff": i.diff,
        })).collect::<Vec<_>>(),
    })
}

fn counts_json(c: &oml_app::app::BindingCounts) -> Value {
    json!({ "tip": c.tip, "latest": c.latest, "pin": c.pin })
}

/// openapi.yaml `ReleaseWithdrawRequest`, closed.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WithdrawBody {
    reason: Option<String>,
}

/// A release as served (openapi.yaml `Release`). No person is named: the
/// acts are two persons', and the read says which state each reached.
pub(crate) fn release_json(r: &ReleaseRecord) -> Value {
    json!({
        "release_id": r.release_id,
        "workspace_id": r.workspace_id,
        "state": r.state.as_str(),
        "label": r.label,
        "manifest_digest": r.manifest_digest,
        "member_count": r.member_count,
        "breaking": r.breaking,
        "proposed_at": r.proposed_at.as_str(),
        "published_at": r.published_at.as_ref().map(EventTime::as_str),
        "withdrawn_at": r.withdrawn_at.as_ref().map(EventTime::as_str),
        "withdraw_reason": r.withdraw_reason,
        "loosens_guardrail": r.loosens_guardrail,
        "acknowledged_at": r.acknowledged_at.as_ref().map(EventTime::as_str),
        "awaits_acknowledgement": r.awaits_acknowledgement(),
    })
}

/// One release with its manifest (openapi.yaml `ReleaseView`).
fn view_json(v: &ReleaseView) -> Value {
    let mut out = release_json(&v.record);
    if let Some(obj) = out.as_object_mut() {
        obj.insert(
            "members".to_owned(),
            Value::Array(
                v.members
                    .iter()
                    .map(|m| {
                        json!({
                            "artifact_id": m.memory_id,
                            "workspace_id": m.workspace_id,
                            "claim_key": m.claim_key,
                            "version": m.version,
                            "kind": m.kind.as_str(),
                            "digest": m.digest,
                            "severity": m.severity,
                        })
                    })
                    .collect(),
            ),
        );
        obj.insert("degraded".to_owned(), json!(v.degraded));
        obj.insert("gates".to_owned(), v.gates.clone());
        obj.insert(
            "latest_by".to_owned(),
            json!(v.latest_by.map(oml_app::domain::release::LatestBy::as_str)),
        );
        if let Some(notes) = &v.notes {
            obj.insert("notes".to_owned(), notes_json(notes, &v.gates));
        }
    }
    out
}

/// Runs one of the console's release acts once its caller is resolved:
/// under the request's `Idempotency-Key` when one is sent, claimed as the
/// cut claims it, so a form sent twice to two `oml-web` processes acts
/// once and the second answers the first's response; without one, at once
/// (ADR-0070 d3 layer 4, d5; review finding console-5). `digest` names the
/// act and its body.
pub(crate) async fn keyed_act<J, S, C, I, Sc, F, Fut>(
    st: &ApiState<J, S, C, I, Sc>,
    headers: &HeaderMap,
    act: &'static str,
    digest: &str,
    work: F,
) -> Result<Response, ApiError>
where
    J: JournalStore + ConnectionStore + WebStore + Clone + 'static,
    S: Signer + 'static,
    C: Clock + 'static,
    I: IdGen + 'static,
    Sc: Scanner + 'static,
    F: FnOnce(ApiState<J, S, C, I, Sc>, Acting<'static>) -> Fut,
    Fut: std::future::Future<Output = Result<Value, ApiError>> + Send + 'static,
{
    let caller: Arc<Caller> = Arc::new(st.acting_caller(headers, None).await?);
    let acting: Acting<'static> = Acting::Session(caller.clone());
    if headers.get("idempotency-key").is_none() {
        let value = work(st.clone(), acting).await?;
        return Ok(json_response(StatusCode::OK, &value));
    }
    let idem = idempotency_key(headers)?;
    let claim = match st.claim(&caller, act, &idem, digest).await? {
        console::Claimed::Replayed(replayed) => return Ok(replayed),
        console::Claimed::Act(claim) => claim,
    };
    let done = work(st.clone(), acting);
    claim
        .run(async move {
            done.await
                .map(|value| console::Acted::new(StatusCode::OK, value))
                .map_err(console::ActFailure::first)
        })
        .await
}

/// The release `value` names on `node` for an act on a published release:
/// its id, or a published or withdrawn release's label, resolved under the
/// caller's own read (openapi `ReleaseRef`; review finding write-6).
async fn published_id<J, S, C, I, Sc>(
    st: &ApiState<J, S, C, I, Sc>,
    acting: &Acting<'_>,
    node: &oml_app::domain::name::Reference,
    value: &str,
) -> Result<Uuid, ApiError>
where
    J: JournalStore + ConnectionStore + WebStore + Clone + 'static,
    S: Signer + 'static,
    C: Clock + 'static,
    I: IdGen + 'static,
    Sc: Scanner + 'static,
{
    if let Ok(id) = Uuid::parse_str(value) {
        return Ok(id);
    }
    st.app
        .release_by_label(acting.bearer(), node.clone(), value)
        .await
        .map_err(|e| map_app_error(e, ErrorContext::Write))
}

fn release_id(value: &str) -> Result<Uuid, ApiError> {
    Uuid::parse_str(value).map_err(|_| {
        ApiError::validation("release is a candidate's id")
            .with_details(json!({ "field": "release" }))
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
    /// `GET /v2/review/releases[?workspace=]` (A4 of 2026-11-30; ADR-0083
    /// d11): the candidates the reviewer key may publish, oldest proposal
    /// first, and the workspaces whose approved content no published
    /// release carries.
    pub(crate) async fn review_releases_route(
        State(st): State<Self>,
        rid: Rid,
        Query(params): Query<HashMap<String, String>>,
        headers: HeaderMap,
    ) -> Response {
        let inner = async {
            let (acting, workspace) = review_list_params(&headers, &params)?;
            let todo = st
                .app
                .release_todo(acting.bearer(), workspace.as_ref())
                .await
                .map_err(|e| map_app_error(e, ErrorContext::Write))?;
            Ok(json_response(
                StatusCode::OK,
                &json!({
                    "items": todo.ratify.iter().map(|r| listed_json(r, &todo.paths)).collect::<Vec<_>>(),
                    "unreleased": todo.unreleased.iter().map(|u| json!({
                        "workspace_id": u.workspace_id,
                        "workspace_path": todo.paths.get(&u.workspace_id),
                        "approved_not_released": u.approved_not_released,
                        "published": u.published,
                    })).collect::<Vec<_>>(),
                    "truncated": todo.truncated,
                }),
            ))
        };
        finish(&rid, inner.await)
    }

    /// `GET /v2/review/withdrawals[?workspace=]` (A4 of 2026-11-30;
    /// ADR-0085 d9): the loosening withdrawals another person made, which
    /// the reviewer key may acknowledge, oldest proposal first.
    pub(crate) async fn review_withdrawals_route(
        State(st): State<Self>,
        rid: Rid,
        Query(params): Query<HashMap<String, String>>,
        headers: HeaderMap,
    ) -> Response {
        let inner = async {
            let (acting, workspace) = review_list_params(&headers, &params)?;
            let todo = st
                .app
                .release_todo(acting.bearer(), workspace.as_ref())
                .await
                .map_err(|e| map_app_error(e, ErrorContext::Write))?;
            Ok(json_response(
                StatusCode::OK,
                &json!({
                    "items": todo.withdrawals.iter().map(|r| listed_json(r, &todo.paths)).collect::<Vec<_>>(),
                    "truncated": todo.truncated,
                }),
            ))
        };
        finish(&rid, inner.await)
    }

    /// `POST /v2/workspaces/{workspace}/releases`, operation
    /// `proposeRelease`: 201 with the candidate. A resubmission under the
    /// same `Idempotency-Key` answers the recorded candidate and cuts
    /// nothing again (ADR-0070 d3 layer 4).
    pub(crate) async fn propose_release_route(
        State(st): State<Self>,
        rid: Rid,
        Path(workspace): Path<String>,
        headers: HeaderMap,
        body: Bytes,
    ) -> Response {
        let inner = async {
            st.require_writes_open()?;
            acting(&headers, None)?;
            let idem = idempotency_key(&headers)?;
            let node = reference("workspace", &workspace)?;
            let caller: Arc<Caller> = Arc::new(st.acting_caller(&headers, None).await?);
            let acting: Acting<'static> = Acting::Session(caller.clone());
            let digest = console::act_digest(&workspace, &body);
            let claim = match st
                .claim(&caller, "workspace.release", &idem, &digest)
                .await?
            {
                console::Claimed::Replayed(replayed) => return Ok(replayed),
                console::Claimed::Act(claim) => claim,
            };
            let st = st.clone();
            claim
                .run(async move {
                    let view =
                        retry_chain(|| st.app.propose_release(acting.bearer(), node.clone()))
                            .await
                            .map_err(|e| {
                                console::ActFailure::first(map_app_error(e, ErrorContext::Write))
                            })?;
                    Ok(console::Acted::new(StatusCode::CREATED, view_json(&view)))
                })
                .await
        };
        finish(&rid, inner.await)
    }

    /// `GET /v2/workspaces/{workspace}/releases[?state=]`, operation
    /// `listReleases`.
    pub(crate) async fn list_releases_route(
        State(st): State<Self>,
        rid: Rid,
        Path(workspace): Path<String>,
        Query(params): Query<HashMap<String, String>>,
        headers: HeaderMap,
    ) -> Response {
        let inner = async {
            let acting = acting(&headers, None)?;
            if let Some(other) = params.keys().find(|k| k.as_str() != "state") {
                return Err(
                    ApiError::validation(format!("unknown query parameter {other}"))
                        .with_details(json!({ "field": other })),
                );
            }
            let state = match params.get("state") {
                None => None,
                Some(s) => Some(ReleaseState::parse(s).ok_or_else(|| {
                    ApiError::validation("state is proposed, published, withdrawn or refused")
                        .with_details(json!({ "field": "state" }))
                })?),
            };
            let node = reference("workspace", &workspace)?;
            let list = st
                .app
                .list_releases(acting.bearer(), node, state)
                .await
                .map_err(|e| map_app_error(e, ErrorContext::Write))?;
            Ok(json_response(
                StatusCode::OK,
                &json!({ "items": list.iter().map(release_json).collect::<Vec<_>>() }),
            ))
        };
        finish(&rid, inner.await)
    }

    /// `GET /v2/workspaces/{workspace}/releases/{release}`, operation
    /// `getRelease`: by a candidate's id or a published label.
    pub(crate) async fn get_release_route(
        State(st): State<Self>,
        rid: Rid,
        Path((workspace, release)): Path<(String, String)>,
        headers: HeaderMap,
    ) -> Response {
        let inner = async {
            let acting = acting(&headers, None)?;
            let node = reference("workspace", &workspace)?;
            let view = st
                .app
                .read_release(acting.bearer(), node, &release)
                .await
                .map_err(|e| map_app_error(e, ErrorContext::Write))?;
            Ok(json_response(StatusCode::OK, &view_json(&view)))
        };
        finish(&rid, inner.await)
    }

    /// `POST /v2/workspaces/{workspace}/releases/{release}/ratify`,
    /// operation `ratifyRelease`: publishes the candidate and binds `label`.
    pub(crate) async fn ratify_release_route(
        State(st): State<Self>,
        rid: Rid,
        Path((workspace, release)): Path<(String, String)>,
        headers: HeaderMap,
        body: Bytes,
    ) -> Response {
        let inner = async {
            st.require_writes_open()?;
            acting(&headers, None)?;
            let node = reference("workspace", &workspace)?;
            let id = release_id(&release)?;
            let req: RatifyBody = parse_json(&headers, &body)?;
            let digest = console::act_digest(&format!("{workspace}/{release}/ratify"), &body);
            keyed_act(
                &st,
                &headers,
                "workspace.release_ratify",
                &digest,
                move |st, acting| async move {
                    retry_chain(|| {
                        st.app
                            .publish_release(acting.bearer(), node.clone(), id, &req.label)
                    })
                    .await
                    .map(|view| view_json(&view))
                    .map_err(|e| map_app_error(e, ErrorContext::Write))
                },
            )
            .await
        };
        finish(&rid, inner.await)
    }

    /// `POST /v2/workspaces/{workspace}/releases/{release}/withdraw`,
    /// operation `withdrawRelease`.
    pub(crate) async fn withdraw_release_route(
        State(st): State<Self>,
        rid: Rid,
        Path((workspace, release)): Path<(String, String)>,
        headers: HeaderMap,
        body: Bytes,
    ) -> Response {
        let inner = async {
            st.require_writes_open()?;
            acting(&headers, None)?;
            let node = reference("workspace", &workspace)?;
            let req: WithdrawBody = parse_json(&headers, &body)?;
            let digest = console::act_digest(&format!("{workspace}/{release}/withdraw"), &body);
            keyed_act(
                &st,
                &headers,
                "workspace.release_withdraw",
                &digest,
                move |st, acting| async move {
                    let id = published_id(&st, &acting, &node, &release).await?;
                    retry_chain(|| {
                        st.app.withdraw_release(
                            acting.bearer(),
                            node.clone(),
                            id,
                            req.reason.as_deref(),
                        )
                    })
                    .await
                    .map(|record| release_json(&record))
                    .map_err(|e| map_app_error(e, ErrorContext::Write))
                },
            )
            .await
        };
        finish(&rid, inner.await)
    }

    /// `POST /v2/workspaces/{workspace}/releases/{release}/acknowledge`,
    /// operation `acknowledgeReleaseWithdrawal`.
    pub(crate) async fn acknowledge_release_route(
        State(st): State<Self>,
        rid: Rid,
        Path((workspace, release)): Path<(String, String)>,
        headers: HeaderMap,
    ) -> Response {
        let inner = async {
            st.require_writes_open()?;
            acting(&headers, None)?;
            let node = reference("workspace", &workspace)?;
            let digest =
                console::act_digest(&format!("{workspace}/{release}/acknowledge"), &Bytes::new());
            keyed_act(
                &st,
                &headers,
                "workspace.release_acknowledge",
                &digest,
                move |st, acting| async move {
                    let id = published_id(&st, &acting, &node, &release).await?;
                    retry_chain(|| {
                        st.app
                            .acknowledge_release_withdrawal(acting.bearer(), node.clone(), id)
                    })
                    .await
                    .map(|record| release_json(&record))
                    .map_err(|e| map_app_error(e, ErrorContext::Write))
                },
            )
            .await
        };
        finish(&rid, inner.await)
    }

    /// `GET /v2/admin/releases?reason=[&workspace=][&state=]`, operation
    /// `adminListReleases`: every release of the tenant, journalled as one
    /// `memory.admin_read` with the reason (ADR-0085 d13; A2 of
    /// 2026-11-30).
    pub(crate) async fn admin_releases_route(
        State(st): State<Self>,
        rid: Rid,
        Query(params): Query<HashMap<String, String>>,
        headers: HeaderMap,
    ) -> Response {
        let inner = async {
            // A journalled read is a write (ADR-0002 d7f).
            st.require_writes_open()?;
            let acting = acting(&headers, None)?;
            if let Some(other) = params
                .keys()
                .find(|k| !["reason", "workspace", "state"].contains(&k.as_str()))
            {
                return Err(
                    ApiError::validation(format!("unknown query parameter {other}"))
                        .with_details(json!({ "field": other })),
                );
            }
            let state = match params.get("state") {
                None => None,
                Some(s) => Some(ReleaseState::parse(s).ok_or_else(|| {
                    ApiError::validation("state is proposed, published, withdrawn or refused")
                        .with_details(json!({ "field": "state" }))
                })?),
            };
            let node = match params.get("workspace") {
                Some(w) => Some(reference("workspace", w)?),
                None => None,
            };
            let list = st
                .app
                .admin_releases(
                    acting.bearer(),
                    node,
                    state,
                    params.get("reason").map(String::as_str),
                )
                .await
                .map_err(|e| map_app_error(e, ErrorContext::Write))?;
            Ok(json_response(
                StatusCode::OK,
                &json!({ "items": list.iter().map(release_json).collect::<Vec<_>>() }),
            ))
        };
        finish(&rid, inner.await)
    }

    /// `GET /v2/admin/releases/{release}?reason=`, operation
    /// `adminGetRelease`: one release of the tenant by its id, with its
    /// manifest, overlays and gate records, journalled as
    /// `memory.admin_read` (ADR-0085 d13; A2 of 2026-11-30).
    pub(crate) async fn admin_release_route(
        State(st): State<Self>,
        rid: Rid,
        Path(release): Path<String>,
        Query(params): Query<HashMap<String, String>>,
        headers: HeaderMap,
    ) -> Response {
        let inner = async {
            // A journalled read is a write (ADR-0002 d7f).
            st.require_writes_open()?;
            let acting = acting(&headers, None)?;
            if let Some(other) = params.keys().find(|k| k.as_str() != "reason") {
                return Err(
                    ApiError::validation(format!("unknown query parameter {other}"))
                        .with_details(json!({ "field": other })),
                );
            }
            let id = release_id(&release)?;
            let view = st
                .app
                .admin_read_release(
                    acting.bearer(),
                    id,
                    params.get("reason").map(String::as_str),
                )
                .await
                .map_err(|e| map_app_error(e, ErrorContext::Write))?;
            Ok(json_response(StatusCode::OK, &view_json(&view)))
        };
        finish(&rid, inner.await)
    }

    /// `GET /v2/workspaces/{workspace}/consumers`, operation
    /// `getConsumers`: the keys a release of the node reaches, by binding,
    /// with the public reach as its own bucket; names to an admin key alone
    /// (ADR-0085 d8; decision 5 of 2026-11-29).
    pub(crate) async fn consumers_route(
        State(st): State<Self>,
        rid: Rid,
        Path(workspace): Path<String>,
        Query(params): Query<HashMap<String, String>>,
        headers: HeaderMap,
    ) -> Response {
        let inner = async {
            let acting = acting(&headers, None)?;
            if let Some(other) = params.keys().next() {
                return Err(
                    ApiError::validation(format!("unknown query parameter {other}"))
                        .with_details(json!({ "field": other })),
                );
            }
            let node = reference("workspace", &workspace)?;
            let c = st
                .app
                .consumers(acting.bearer(), node)
                .await
                .map_err(|e| map_app_error(e, ErrorContext::Write))?;
            let mut out = json!({
                "workspace_id": c.workspace_id,
                "by_binding": counts_json(&c.by_binding),
                "via_public": counts_json(&c.via_public),
                "scopes": c.scopes.iter().map(|(w, n)| json!({ "workspace_id": w, "keys": n })).collect::<Vec<_>>(),
            });
            if let (Some(keys), Some(obj)) = (&c.keys, out.as_object_mut()) {
                obj.insert(
                    "keys".to_owned(),
                    json!(
                        keys.iter()
                            .map(|k| json!({
                                "key_id": k.key_id,
                                "name": k.name,
                                "binding": k.binding,
                                "via_public": k.via_public,
                            }))
                            .collect::<Vec<_>>()
                    ),
                );
            }
            Ok(json_response(StatusCode::OK, &out))
        };
        finish(&rid, inner.await)
    }

    /// `POST /v2/workspaces/{workspace}/restore {to}`, operation
    /// `restoreRelease`: the caller's own held supersessions and
    /// retirements that return the subtree to the release `to` (ADR-0085
    /// d11; decision 13 of 2026-11-29). Each write is idempotent on the
    /// release and the version it supersedes.
    pub(crate) async fn restore_release_route(
        State(st): State<Self>,
        rid: Rid,
        Path(workspace): Path<String>,
        headers: HeaderMap,
        body: Bytes,
    ) -> Response {
        let inner = async {
            st.require_writes_open()?;
            acting(&headers, None)?;
            let node = reference("workspace", &workspace)?;
            let req: RestoreBody = parse_json(&headers, &body)?;
            let digest = console::act_digest(&format!("{workspace}/restore"), &body);
            keyed_act(
                &st,
                &headers,
                "workspace.restore",
                &digest,
                move |st, acting| async move {
                    // On the heap: the restore's future outgrows a 2 MiB
                    // worker stack in a debug build (review finding data-2).
                    let done = Box::pin(st.app.restore_release(acting.bearer(), node, &req.to))
                        .await
                        .map_err(|e| map_app_error(e, ErrorContext::Write))?;
                    Ok(json!({ "items": done.iter().map(|d| json!({
                    "workspace_id": d.workspace_id,
                    "claim_key": d.claim_key,
                    "action": d.action,
                    "artifact_id": d.artifact_id,
                    "reason": d.reason,
                })).collect::<Vec<_>>() }))
                },
            )
            .await
        };
        finish(&rid, inner.await)
    }

    /// `POST /v2/workspaces/{workspace}/releases/{release}/gates/{gate}/override`,
    /// operation `overrideReleaseGate` (ADR-0086 d6): a ratifier waives one
    /// failing case or blocking finding, answered with the gate's record.
    pub(crate) async fn override_gate_route(
        State(st): State<Self>,
        rid: Rid,
        Path((workspace, release, gate)): Path<(String, String, String)>,
        headers: HeaderMap,
        body: Bytes,
    ) -> Response {
        let inner = async {
            st.require_writes_open()?;
            let acting = acting(&headers, None)?;
            let node = reference("workspace", &workspace)?;
            let id = release_id(&release)?;
            let req: OverrideBody = parse_json(&headers, &body)?;
            let record = retry_chain(|| {
                st.app.override_gate(
                    acting.bearer(),
                    node.clone(),
                    id,
                    &gate,
                    &req.reason,
                    (req.case.as_deref(), req.finding.as_deref()),
                )
            })
            .await
            .map_err(|e| map_app_error(e, ErrorContext::Write))?;
            Ok(json_response(
                StatusCode::OK,
                &json!({
                    "release_id": id,
                    "gate": record.gate.as_str(),
                    "outcome": record.outcome.as_str(),
                    "manifest_digest": record.manifest_digest,
                    "open": record.open_items(),
                    "overrides": record.overrides.iter().map(oml_app::domain::release::GateOverride::to_json).collect::<Vec<_>>(),
                }),
            ))
        };
        finish(&rid, inner.await)
    }
}

/// The caller and the one query parameter, `workspace`, of the two release
/// review lists.
fn review_list_params<'h>(
    headers: &'h HeaderMap,
    params: &HashMap<String, String>,
) -> Result<(Acting<'h>, Option<oml_app::domain::name::Reference>), ApiError> {
    let acting = acting(headers, None)?;
    if let Some(other) = params.keys().find(|k| k.as_str() != "workspace") {
        return Err(
            ApiError::validation(format!("unknown query parameter {other}"))
                .with_details(json!({ "field": other })),
        );
    }
    let workspace = params
        .get("workspace")
        .map(|w| reference("workspace", w))
        .transpose()?;
    Ok((acting, workspace))
}

/// A release on a review list: as served, with its workspace's path.
fn listed_json(r: &ReleaseRecord, paths: &std::collections::BTreeMap<Uuid, String>) -> Value {
    let mut v = release_json(r);
    if let Some(obj) = v.as_object_mut() {
        obj.insert(
            "workspace_path".to_owned(),
            json!(paths.get(&r.workspace_id)),
        );
    }
    v
}
