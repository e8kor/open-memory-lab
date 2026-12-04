//! Test runs, impact reports and the release gates over HTTP (ADR-0086
//! d2, d3, d6; ADR-0087 d1; decision 15 of 2026-11-29; A7 of 2026-11-30):
//! `POST|GET /v2/workspaces/{workspace}/test-runs[/{run}]`, `GET
//! .../impact?candidate=&baseline=latest`, `GET|POST .../gates`, `POST
//! .../gates/{proposal}/ratify` and `GET /v2/review/gates`.

use std::collections::HashMap;

use axum::body::Bytes;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use serde::Deserialize;
use serde_json::{Value, json};
use uuid::Uuid;

use oml_app::app::{GateListView, ReviewGates};
use oml_app::domain::EventTime;
use oml_app::ports::{Clock, ConnectionStore, IdGen, JournalStore, Scanner, Signer, WebStore};
use oml_app::types::{GateListProposal, ImpactRecord, TestRunRecord};

use crate::error::{ApiError, ErrorContext, map_app_error};
use crate::traffic::Rid;
use crate::{ApiState, acting, finish, json_response, parse_json, reference, retry_chain};

/// openapi.yaml `TestRunRequest`, closed.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TestRunBody {
    against: Option<String>,
}

/// openapi.yaml `GateListRequest`, closed.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct GatesBody {
    gates: Vec<String>,
}

/// A test run as served (openapi.yaml `TestRun`): never the key's name.
pub(crate) fn run_json(r: &TestRunRecord) -> Value {
    json!({
        "run_id": r.run_id,
        "workspace_id": r.workspace_id,
        "against": r.against,
        "release_id": r.release_id,
        "target_digest": r.target_digest,
        "scope_digest": r.scope_digest,
        "server_version": r.server_version,
        "gate": r.gate,
        "advisory": !r.gate,
        "created_at": r.created_at.as_str(),
        "cases": r.results.get("cases").cloned().unwrap_or_else(|| Value::Array(Vec::new())),
        "passed": r.cases.iter().filter(|c| c.outcome == oml_app::domain::test_case::Outcome::Pass).count(),
        "failed": r.failing().len(),
    })
}

fn impact_json(r: &ImpactRecord) -> Value {
    let mut out = r.report.clone();
    if let Some(obj) = out.as_object_mut() {
        obj.insert("report_digest".to_owned(), json!(r.report_digest));
        obj.insert("computed_at".to_owned(), json!(r.computed_at.as_str()));
    }
    out
}

fn proposal_json(p: &GateListProposal) -> Value {
    json!({
        "proposal_id": p.proposal_id,
        "workspace_id": p.workspace_id,
        "gates": p.gates.names(),
        "state": p.state(),
        "proposed_at": p.proposed_at.as_str(),
        "ratified_at": p.ratified_at.as_ref().map(EventTime::as_str),
    })
}

fn list_json(l: &GateListView, pending: Option<&GateListProposal>) -> Value {
    json!({
        "workspace_id": l.workspace_id,
        "gates": l.gates.names(),
        "default": !l.set,
        "pending": pending.map(proposal_json),
    })
}

fn review_json(r: &ReviewGates) -> Value {
    json!({
        "items": r.gates.iter().map(|g| json!({
            "release_id": g.release_id,
            "workspace_id": g.workspace_id,
            "manifest_digest": g.manifest_digest,
            "gate": g.gate.as_str(),
            "state": g.state,
            "open": g.open,
        })).collect::<Vec<_>>(),
        "proposals": r.proposals.iter().map(proposal_json).collect::<Vec<_>>(),
    })
}

fn no_params(params: &HashMap<String, String>, allowed: &[&str]) -> Result<(), ApiError> {
    match params.keys().find(|k| !allowed.contains(&k.as_str())) {
        Some(other) => Err(
            ApiError::validation(format!("unknown query parameter {other}"))
                .with_details(json!({ "field": other })),
        ),
        None => Ok(()),
    }
}

fn id(field: &'static str, value: &str) -> Result<Uuid, ApiError> {
    Uuid::parse_str(value).map_err(|_| {
        ApiError::validation(format!("{field} is an id")).with_details(json!({ "field": field }))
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
    /// `POST /v2/workspaces/{workspace}/test-runs`, operation `runTests`:
    /// 201 with the run and its full result.
    pub(crate) async fn run_tests_route(
        State(st): State<Self>,
        rid: Rid,
        Path(workspace): Path<String>,
        headers: HeaderMap,
        body: Bytes,
    ) -> Response {
        let inner = async {
            st.require_writes_open()?;
            let acting = acting(&headers, None)?;
            let node = reference("workspace", &workspace)?;
            let req: TestRunBody = parse_json(&headers, &body)?;
            let against = req.against.unwrap_or_else(|| "tip".to_owned());
            let run = retry_chain(|| st.app.run_tests(acting.bearer(), node.clone(), &against))
                .await
                .map_err(|e| map_app_error(e, ErrorContext::Write))?;
            Ok(json_response(StatusCode::CREATED, &run_json(&run)))
        };
        finish(&rid, inner.await)
    }

    /// `GET /v2/workspaces/{workspace}/test-runs/{run}`, operation
    /// `getTestRun`.
    pub(crate) async fn get_test_run_route(
        State(st): State<Self>,
        rid: Rid,
        Path((workspace, run)): Path<(String, String)>,
        headers: HeaderMap,
    ) -> Response {
        let inner = async {
            let acting = acting(&headers, None)?;
            let node = reference("workspace", &workspace)?;
            let run_id = id("run", &run)?;
            let run = st
                .app
                .read_test_run(acting.bearer(), node, run_id)
                .await
                .map_err(|e| map_app_error(e, ErrorContext::Write))?;
            Ok(json_response(StatusCode::OK, &run_json(&run)))
        };
        finish(&rid, inner.await)
    }

    /// `GET /v2/workspaces/{workspace}/impact?candidate=&baseline=latest`,
    /// operation `getImpactReport`.
    pub(crate) async fn impact_route(
        State(st): State<Self>,
        rid: Rid,
        Path(workspace): Path<String>,
        Query(params): Query<HashMap<String, String>>,
        headers: HeaderMap,
    ) -> Response {
        let inner = async {
            // The read may seal the report and record gate 4, so it waits
            // on the fork check as every write does (ADR-0002 d7).
            st.require_writes_open()?;
            let acting = acting(&headers, None)?;
            no_params(&params, &["candidate", "baseline"])?;
            if params.get("baseline").is_some_and(|b| b != "latest") {
                return Err(ApiError::validation("baseline is latest")
                    .with_details(json!({ "field": "baseline" })));
            }
            let candidate = id(
                "candidate",
                params.get("candidate").map_or("", String::as_str),
            )?;
            let node = reference("workspace", &workspace)?;
            let report = retry_chain(|| {
                st.app
                    .impact_report(acting.bearer(), node.clone(), candidate)
            })
            .await
            .map_err(|e| map_app_error(e, ErrorContext::Write))?;
            Ok(json_response(StatusCode::OK, &impact_json(&report)))
        };
        finish(&rid, inner.await)
    }

    /// `GET /v2/workspaces/{workspace}/gates`, operation `getGateList`.
    pub(crate) async fn gate_list_route(
        State(st): State<Self>,
        rid: Rid,
        Path(workspace): Path<String>,
        headers: HeaderMap,
    ) -> Response {
        let inner = async {
            let acting = acting(&headers, None)?;
            let node = reference("workspace", &workspace)?;
            let (list, pending) = st
                .app
                .workspace_gates(acting.bearer(), node)
                .await
                .map_err(|e| map_app_error(e, ErrorContext::Write))?;
            Ok(json_response(
                StatusCode::OK,
                &list_json(&list, pending.as_ref()),
            ))
        };
        finish(&rid, inner.await)
    }

    /// `POST /v2/workspaces/{workspace}/gates {gates}`, operation
    /// `proposeGates`: 201 with the pending proposal.
    pub(crate) async fn propose_gates_route(
        State(st): State<Self>,
        rid: Rid,
        Path(workspace): Path<String>,
        headers: HeaderMap,
        body: Bytes,
    ) -> Response {
        let inner = async {
            st.require_writes_open()?;
            let acting = acting(&headers, None)?;
            let node = reference("workspace", &workspace)?;
            let req: GatesBody = parse_json(&headers, &body)?;
            let p = retry_chain(|| {
                st.app
                    .propose_gates(acting.bearer(), node.clone(), &req.gates)
            })
            .await
            .map_err(|e| map_app_error(e, ErrorContext::Write))?;
            Ok(json_response(StatusCode::CREATED, &proposal_json(&p)))
        };
        finish(&rid, inner.await)
    }

    /// `POST /v2/workspaces/{workspace}/gates/{proposal}/ratify`, operation
    /// `ratifyGates`.
    pub(crate) async fn ratify_gates_route(
        State(st): State<Self>,
        rid: Rid,
        Path((workspace, proposal)): Path<(String, String)>,
        headers: HeaderMap,
    ) -> Response {
        let inner = async {
            st.require_writes_open()?;
            let acting = acting(&headers, None)?;
            let node = reference("workspace", &workspace)?;
            let proposal_id = id("proposal", &proposal)?;
            let p = retry_chain(|| {
                st.app
                    .ratify_gates(acting.bearer(), node.clone(), proposal_id)
            })
            .await
            .map_err(|e| map_app_error(e, ErrorContext::Write))?;
            Ok(json_response(StatusCode::OK, &proposal_json(&p)))
        };
        finish(&rid, inner.await)
    }

    /// `POST /v2/workspaces/{workspace}/gates/{proposal}/withdraw`,
    /// operation `withdrawGates` (ADR-0086 F1-1): the proposer's person
    /// ends a pending proposal.
    pub(crate) async fn withdraw_gates_route(
        State(st): State<Self>,
        rid: Rid,
        Path((workspace, proposal)): Path<(String, String)>,
        headers: HeaderMap,
    ) -> Response {
        finish(
            &rid,
            Self::end_gates(&st, &workspace, &proposal, &headers, false).await,
        )
    }

    /// `POST /v2/workspaces/{workspace}/gates/{proposal}/reject`, operation
    /// `rejectGates` (ADR-0086 F1-1): another person's reviewer key ends a
    /// pending proposal.
    pub(crate) async fn reject_gates_route(
        State(st): State<Self>,
        rid: Rid,
        Path((workspace, proposal)): Path<(String, String)>,
        headers: HeaderMap,
    ) -> Response {
        finish(
            &rid,
            Self::end_gates(&st, &workspace, &proposal, &headers, true).await,
        )
    }

    /// A withdrawal or a rejection, under the request's `Idempotency-Key`
    /// when one is sent, as the ladder's pair and the release acts claim
    /// it, so a resend answers the recorded end rather than
    /// `access.not_found` (ADR-0070 d3 layer 4, d5; review finding
    /// server-new-3); without one, at once.
    async fn end_gates(
        st: &Self,
        workspace: &str,
        proposal: &str,
        headers: &HeaderMap,
        reject: bool,
    ) -> Result<Response, ApiError> {
        st.require_writes_open()?;
        acting(headers, None)?;
        let node = reference("workspace", workspace)?;
        let proposal_id = id("proposal", proposal)?;
        let (act, route) = if reject {
            ("workspace.gates_reject", "reject")
        } else {
            ("workspace.gates_withdraw", "withdraw")
        };
        let digest = crate::console::act_digest(
            &format!("{workspace}/gates/{route}"),
            &Bytes::from(proposal_id.to_string()),
        );
        crate::releases::keyed_act(st, headers, act, &digest, move |st, acting| async move {
            retry_chain(|| async {
                if reject {
                    st.app
                        .reject_gates(acting.bearer(), node.clone(), proposal_id)
                        .await
                } else {
                    st.app
                        .withdraw_gates(acting.bearer(), node.clone(), proposal_id)
                        .await
                }
            })
            .await
            .map(|p| proposal_json(&p))
            .map_err(|e| map_app_error(e, ErrorContext::Write))
        })
        .await
    }

    /// `GET /v2/review/gates`, operation `reviewGates`: the Gate overrides
    /// group (ADR-0083 d11).
    pub(crate) async fn review_gates_route(
        State(st): State<Self>,
        rid: Rid,
        Query(params): Query<HashMap<String, String>>,
        headers: HeaderMap,
    ) -> Response {
        let inner = async {
            let acting = acting(&headers, None)?;
            no_params(&params, &[])?;
            let r = st
                .app
                .review_gates(acting.bearer())
                .await
                .map_err(|e| map_app_error(e, ErrorContext::Write))?;
            Ok(json_response(StatusCode::OK, &review_json(&r)))
        };
        finish(&rid, inner.await)
    }
}
