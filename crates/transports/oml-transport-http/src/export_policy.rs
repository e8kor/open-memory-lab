//! The tenant's export policy and allowances (ADR-0084 d10, I9's note of
//! 2026-12-03; #463): `GET` and `PUT /v2/tenant/export-policy` and `POST
//! /v2/workspaces/{workspace}/export-allowance`. Each change is an admin
//! act; loosening and any allowance wait on a second admin person outside
//! `sole_admin` (ADR-0097 d5). Nothing here reads content.

use std::sync::Arc;

use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use serde::Deserialize;
use serde_json::{Value, json};

use oml_app::domain::export::ExportPolicy;
use oml_app::ports::{Clock, ConnectionStore, IdGen, JournalStore, Scanner, Signer, WebStore};
use oml_app::types::{Bearer, ExportActTaken, ExportSettings};

use crate::error::{ApiError, ErrorContext, map_app_error};
use crate::time::parse_date_time;
use crate::traffic::Rid;
use crate::{
    ApiState, bearer, console, finish, idempotency_key, json_response, parse_json, reference,
    retry_chain,
};

/// openapi.yaml `ExportPolicyRequest`, closed.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PolicyBody {
    policy: String,
    /// The admin act's reason (ADR-0097 d26).
    reason: Option<String>,
}

/// openapi.yaml `ExportAllowanceRequest`, closed.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AllowanceBody {
    /// An RFC 3339 instant; absent, the allowance has no end.
    until: Option<String>,
    /// The admin act's reason (ADR-0097 d26).
    reason: Option<String>,
}

/// openapi.yaml `ExportSettings`.
fn settings_json(settings: &ExportSettings) -> Value {
    json!({
        "policy": settings.policy.as_str(),
        "allowances": settings.allowances.iter().map(|a| json!({
            "workspace_id": a.workspace_id,
            "until": a.until.as_ref().map(oml_app::domain::EventTime::as_str),
            "set_by_key_id": a.set_by_key_id,
            "in_force": a.until.as_ref().is_none_or(|u| u.unix_micros() > settings.at.unix_micros()),
        })).collect::<Vec<_>>(),
    })
}

/// 202 with the pending act, or 200 with the settings as they now stand.
fn taken_answer(taken: &ExportActTaken) -> (StatusCode, Value) {
    match &taken.pending {
        Some(act) => (StatusCode::ACCEPTED, crate::admin_acts::admin_act_json(act)),
        None => (StatusCode::OK, settings_json(&taken.now)),
    }
}

/// [`taken_answer`] as a response.
fn taken_response(taken: &ExportActTaken) -> Response {
    let (status, body) = taken_answer(taken);
    json_response(status, &body)
}

impl<J, S, C, I, Sc> ApiState<J, S, C, I, Sc>
where
    J: JournalStore + ConnectionStore + WebStore + Clone + 'static,
    S: Signer + 'static,
    C: Clock + 'static,
    I: IdGen + 'static,
    Sc: Scanner + 'static,
{
    /// `GET /v2/tenant/export-policy`: the policy and the allowances.
    pub(crate) async fn export_settings_route(
        State(st): State<Self>,
        rid: Rid,
        headers: HeaderMap,
    ) -> Response {
        let result = async {
            let token = bearer(&headers)?;
            let settings = st
                .app
                .export_settings(&token)
                .await
                .map_err(|e| map_app_error(e, ErrorContext::Write))?;
            Ok(json_response(StatusCode::OK, &settings_json(&settings)))
        }
        .await;
        finish(&rid, result)
    }

    /// `PUT /v2/tenant/export-policy`: sets the policy, journalled as
    /// `tenant.export_policy_set`.
    pub(crate) async fn set_export_policy_route(
        State(st): State<Self>,
        rid: Rid,
        headers: HeaderMap,
        body: Bytes,
    ) -> Response {
        let result: Result<Response, ApiError> = async {
            st.require_writes_open()?;
            let token = bearer(&headers)?;
            // No Idempotency-Key: a PUT replaces, and the policy the tenant
            // holds already journals nothing.
            let req: PolicyBody = parse_json(&headers, &body)?;
            let policy = ExportPolicy::parse(&req.policy).ok_or_else(|| {
                ApiError::validation(format!(
                    "policy must be off, own_root or allowed, not {:?}",
                    req.policy
                ))
                .with_details(json!({ "field": "/policy" }))
            })?;
            let taken = retry_chain(|| {
                st.app
                    .set_export_policy(&token, policy, req.reason.as_deref())
            })
            .await
            .map_err(|e| map_app_error(e, ErrorContext::Write))?;
            Ok(taken_response(&taken))
        }
        .await;
        finish(&rid, result)
    }

    /// `POST /v2/workspaces/{workspace}/export-allowance`: allows one
    /// workspace's export under `own_root`, journalled as
    /// `export.allowance_set`.
    pub(crate) async fn set_export_allowance_route(
        State(st): State<Self>,
        rid: Rid,
        Path(workspace_id): Path<String>,
        headers: HeaderMap,
        body: Bytes,
    ) -> Response {
        let result: Result<Response, ApiError> = async {
            st.require_writes_open()?;
            let idem = idempotency_key(&headers)?;
            let workspace = reference("workspace", &workspace_id)?;
            let req: AllowanceBody = parse_json(&headers, &body)?;
            let until = req
                .until
                .as_deref()
                .map(|u| {
                    parse_date_time(u).ok_or_else(|| {
                        ApiError::validation(
                            "until is an RFC 3339 instant with its offset, such as 2026-12-31T17:00:00Z",
                        )
                        .with_details(json!({ "field": "/until" }))
                    })
                })
                .transpose()?;
            // The key is claimed before the act, so a resubmission after a
            // lost answer replays the first act's answer rather than opening
            // a second pending act (http-api.md idempotency; review finding
            // admin-9).
            let caller = Arc::new(st.console_caller(&headers).await?);
            let digest = console::act_digest(&workspace_id, &body);
            let claim = match st
                .claim(&caller, "export.allowance_set", &idem, &digest)
                .await?
            {
                console::Claimed::Replayed(replayed) => return Ok(replayed),
                console::Claimed::Act(claim) => claim,
            };
            let st = st.clone();
            claim
                .run(async move {
                    let taken = retry_chain(|| {
                        st.app.set_export_allowance(
                            Bearer::Session(&caller),
                            workspace.clone(),
                            until.clone(),
                            req.reason.as_deref(),
                        )
                    })
                    .await
                    .map_err(|e| {
                        console::ActFailure::first(map_app_error(e, ErrorContext::Write))
                    })?;
                    let (status, answer) = taken_answer(&taken);
                    Ok(console::Acted::new(status, answer))
                })
                .await
        }
        .await;
        finish(&rid, result)
    }
}
