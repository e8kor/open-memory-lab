//! The allowlist's three lab routes (ADR-0045 d2): `GET /v2/web/emails`,
//! `POST /v2/web/emails` and `POST /v2/web/emails/remove`, admin by key
//! role. The email travels in a body, never in a path or query string, and
//! the listing's cursor is an email's digest, so no proxy log records an
//! address.

use axum::body::Bytes;
use axum::extract::rejection::QueryRejection;
use axum::extract::{Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use serde::Deserialize;
use serde_json::{Value, json};

use oml_app::app::UserRow;
use oml_app::domain::Sha256Hash;
use oml_app::domain::name::Name;
use oml_app::domain::web::Email;
use oml_app::ports::{Clock, ConnectionStore, IdGen, JournalStore, Scanner, Signer, WebStore};
use oml_app::types::{WebEmailRequest, WebEntry};

use crate::error::{ApiError, ErrorContext, map_app_error};
use crate::traffic::Rid;
use crate::{
    ApiState, acting, finish, idempotency_key, json_response, page_params, parse_json, retry_chain,
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AllowBody {
    email: Option<String>,
    user: Option<String>,
    admin: Option<bool>,
    /// The admin's reason; an admin flag that waits on a second admin
    /// person requires it (ADR-0097 d5, d26).
    #[serde(default)]
    reason: Option<String>,
    /// Accepted and changes nothing: the last admin entry is kept on every
    /// surface (ADR-0097 d25, d27 item 4).
    #[allow(
        dead_code,
        reason = "accepted so an older client's request still parses; the guard holds whatever it says"
    )]
    keep_an_admin: Option<bool>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RemoveBody {
    email: Option<String>,
    /// Refuse removing the tenant's last admin entry (ADR-0045 d10).
    keep_an_admin: Option<bool>,
    /// The accept's alone: the admin flag the person reviewed, which the
    /// entry must still carry (the operator's decision of 2026-11-20).
    admin: Option<bool>,
    /// The admin's reason, which removing another admin person's entry
    /// requires (ADR-0097 d8, d26).
    #[serde(default)]
    reason: Option<String>,
}

fn entry_json(entry: &WebEntry) -> Value {
    json!({
        "email": entry.email.as_str(),
        "user": entry.user.as_str(),
        "admin": entry.admin,
        "pending": entry.pending,
    })
}

/// A person's counts as the users listing and whoami's `person` serve them
/// (ADR-0068 d5; ADR-0071 d2; ADR-0095 d4; ADR-0086 d5): the stocks, and the
/// month's versions submitted, recalls and test runs.
pub(crate) fn counts_json(usage: &oml_app::types::UserUsage) -> Value {
    json!({
        "memories": usage.memories,
        "text_bytes": usage.text_bytes,
        "writes": usage.writes,
        // This month's recalls, a count with no limit (ADR-0096 d9).
        "recalls": usage.recalls,
        "keys": usage.keys,
        "connections": usage.connections,
        "workspaces": usage.workspaces,
        // This month's test runs, a count with no limit (ADR-0086 d5).
        "test_runs": usage.test_runs,
    })
}

/// A person's limits as the users listing and whoami's `person` serve them:
/// every quota by name, an unlimited one null (ADR-0071 d5).
pub(crate) fn limits_json(quotas: &oml_app::domain::signup::Quotas) -> Value {
    oml_app::domain::signup::Quota::ALL
        .iter()
        .map(|q| {
            let limit = quotas.get(*q);
            (
                q.as_str().to_owned(),
                json!((limit != oml_app::domain::signup::UNLIMITED).then_some(limit)),
            )
        })
        .collect::<serde_json::Map<_, _>>()
        .into()
}

/// One person as `GET /v2/web/users` serves them, and as the quota
/// update answers (ADR-0068 d5; ADR-0070 d5 #8).
pub(crate) fn user_row_json(u: &UserRow) -> Value {
    json!({
        "user": u.user.as_str(),
        "signed_up": u.signed_up,
        "disabled": u.disabled,
        "under_quotas": u.under_quotas,
        "usage": counts_json(&u.usage),
        "quotas": limits_json(&u.quotas),
        "profile": u.profile,
        "period": u.period,
        "admin_keys": u.admin_keys,
    })
}

fn email_field(value: Option<&str>) -> Result<Email, ApiError> {
    let value = value.ok_or_else(|| {
        ApiError::validation("email is required").with_details(json!({ "field": "/email" }))
    })?;
    Email::parse(value)
        .map_err(|e| ApiError::validation(e.to_string()).with_details(json!({ "field": "/email" })))
}

impl<J, S, C, I, Sc> ApiState<J, S, C, I, Sc>
where
    J: JournalStore + ConnectionStore + WebStore + Clone + 'static,
    S: Signer + 'static,
    C: Clock + 'static,
    I: IdGen + 'static,
    Sc: Scanner + 'static,
{
    pub(crate) async fn list_web_emails(
        State(st): State<Self>,
        rid: Rid,
        query: Result<Query<Vec<(String, String)>>, QueryRejection>,
        headers: HeaderMap,
    ) -> Response {
        let result = match query {
            Ok(Query(params)) => Self::list_web_emails_inner(&st, &params, &headers).await,
            Err(e) => Err(ApiError::validation(format!(
                "the query string is not this operation's shape: {e}"
            ))),
        };
        finish(&rid, result)
    }

    pub(crate) async fn list_web_users(
        State(st): State<Self>,
        rid: Rid,
        headers: HeaderMap,
    ) -> Response {
        finish(&rid, Self::list_web_users_inner(&st, &headers).await)
    }

    /// `GET /v2/web/users`, admin by key role (ADR-0068 d5, d6, d11): the
    /// sign-up mode, whether sign-ups share one address bucket, each
    /// person's usage and limits, and the pending deletion requests.
    async fn list_web_users_inner(st: &Self, headers: &HeaderMap) -> Result<Response, ApiError> {
        let acting = acting(headers, None)?;
        let (users, deletions) = st
            .app
            .signup_overview(acting.bearer())
            .await
            .map_err(|e| map_app_error(e, ErrorContext::Write))?;
        let policy = st.app.signup_policy();
        Ok(json_response(
            StatusCode::OK,
            &json!({
                "mode": policy.map_or("allowlist", |p| p.mode.as_str()),
                "address_limit_shared": !st.traffic.proxies_trusted(),
                "users": users.iter().map(user_row_json).collect::<Vec<_>>(),
                "deletions": deletions.iter().map(|d| json!({
                    "user": d.user.as_str(),
                    "requested_at": d.requested_at.as_str(),
                })).collect::<Vec<_>>(),
            }),
        ))
    }

    /// `GET /v2/web/emails`: one page of the tenant's entries, after the
    /// cursor, which is the hex of the last entry's email digest.
    async fn list_web_emails_inner(
        st: &Self,
        params: &[(String, String)],
        headers: &HeaderMap,
    ) -> Result<Response, ApiError> {
        let acting = acting(headers, None)?;
        let (limit, cursor) = page_params(params)?;
        let after = cursor
            .map(|c| {
                hex::decode(c)
                    .ok()
                    .and_then(|b| <[u8; 32]>::try_from(b).ok())
                    .map(Sha256Hash)
                    .ok_or_else(|| {
                        ApiError::validation("cursor is not a cursor this listing served")
                            .with_details(json!({ "field": "cursor" }))
                    })
            })
            .transpose()?;
        let entries = st
            .app
            .list_web_emails(acting.bearer(), after.as_ref(), limit)
            .await
            .map_err(|e| map_app_error(e, ErrorContext::Write))?;
        let next_cursor = (entries.len() == limit)
            .then(|| entries.last().map(|e| hex::encode(e.email.digest().0)))
            .flatten();
        Ok(json_response(
            StatusCode::OK,
            &json!({
                "items": entries.iter().map(entry_json).collect::<Vec<_>>(),
                "next_cursor": next_cursor,
            }),
        ))
    }

    pub(crate) async fn allow_web_email(
        State(st): State<Self>,
        rid: Rid,
        headers: HeaderMap,
        body: Bytes,
    ) -> Response {
        finish(
            &rid,
            Self::allow_web_email_inner(&st, &headers, &body).await,
        )
    }

    /// `POST /v2/web/emails`: adds an entry or changes one, journalled with
    /// the email's digest; answers the entry as stored.
    async fn allow_web_email_inner(
        st: &Self,
        headers: &HeaderMap,
        body: &Bytes,
    ) -> Result<Response, ApiError> {
        st.require_writes_open()?;
        acting(headers, None)?;
        let idem = idempotency_key(headers)?;
        // The key is claimed before the act, so a resubmission, or a second
        // send racing the first, answers the recorded entry and changes
        // nothing again (ADR-0070 d3 layer 4, d5; #233).
        // The act runs as the caller this request just resolved, so the
        // request costs one of its key's rate, not two (#253).
        let caller = std::sync::Arc::new(st.console_caller(headers).await?);
        let acting: crate::Acting<'static> = crate::Acting::Session(caller.clone());
        let digest = crate::console::act_digest("", body);
        let claim = match st
            .claim(&caller, "web.email_allowed", &idem, &digest)
            .await?
        {
            crate::console::Claimed::Replayed(replayed) => return Ok(replayed),
            crate::console::Claimed::Act(claim) => claim,
        };
        let req: AllowBody = parse_json(headers, body)?;
        let email = email_field(req.email.as_deref())?;
        let user = req
            .user
            .as_deref()
            .ok_or_else(|| {
                ApiError::validation("user is required").with_details(json!({ "field": "/user" }))
            })
            .and_then(|u| {
                Name::parse(u).map_err(|e| {
                    ApiError::validation(e.to_string()).with_details(json!({ "field": "/user" }))
                })
            })?;
        let admin = req.admin.ok_or_else(|| {
            ApiError::validation("admin is required").with_details(json!({ "field": "/admin" }))
        })?;
        let request = WebEmailRequest { email, user, admin };
        // The last live admin entry is kept whatever the caller sends;
        // `keep_an_admin` is still read, and changes nothing (ADR-0097 d25,
        // d27 item 4).
        let keep = true;
        let reason = req.reason.clone();
        let st = st.clone();
        claim
            .run(async move {
                let (entry, _) = retry_chain(|| {
                    st.app.allow_web_email_with_reason(
                        acting.bearer(),
                        &request,
                        keep,
                        reason.as_deref(),
                    )
                })
                .await
                .map_err(|e| {
                    crate::console::ActFailure::first(map_app_error(e, ErrorContext::Write))
                })?;
                Ok(crate::console::Acted::new(
                    StatusCode::OK,
                    entry_json(&entry),
                ))
            })
            .await
    }

    pub(crate) async fn remove_web_email(
        State(st): State<Self>,
        rid: Rid,
        headers: HeaderMap,
        body: Bytes,
    ) -> Response {
        finish(
            &rid,
            Self::remove_web_email_inner(&st, &headers, &body).await,
        )
    }

    /// `POST /v2/web/emails/remove`: the entry and its sessions end; the
    /// user's agent keys keep working (ADR-0045 d13).
    async fn remove_web_email_inner(
        st: &Self,
        headers: &HeaderMap,
        body: &Bytes,
    ) -> Result<Response, ApiError> {
        st.require_writes_open()?;
        acting(headers, None)?;
        let idem = idempotency_key(headers)?;
        // The act runs as the caller this request just resolved, so the
        // request costs one of its key's rate, not two (#253).
        let caller = std::sync::Arc::new(st.console_caller(headers).await?);
        let acting: crate::Acting<'static> = crate::Acting::Session(caller.clone());
        let digest = crate::console::act_digest("", body);
        let claim = match st
            .claim(&caller, "web.email_removed", &idem, &digest)
            .await?
        {
            crate::console::Claimed::Replayed(replayed) => return Ok(replayed),
            crate::console::Claimed::Act(claim) => claim,
        };
        let req: RemoveBody = parse_json(headers, body)?;
        if req.admin.is_some() {
            return Err(ApiError::validation("admin is the accept's alone")
                .with_details(json!({ "field": "/admin" })));
        }
        let email = email_field(req.email.as_deref())?;
        // The last live admin entry is kept whatever the caller sends;
        // `keep_an_admin` is still read, and changes nothing (ADR-0097 d25,
        // d27 item 4).
        let keep = true;
        let reason = req.reason.clone();
        let st = st.clone();
        claim
            .run(async move {
                let (_, seq, event_id) = retry_chain(|| {
                    st.app.remove_web_email_with_reason(
                        acting.bearer(),
                        &email,
                        keep,
                        reason.as_deref(),
                    )
                })
                .await
                .map_err(|e| crate::console::ActFailure::first(map_app_error(e, ErrorContext::Write)))?;
                Ok(crate::console::Acted::new(
                    StatusCode::OK,
                    json!({ "journal_seq": seq, "event_id": event_id.to_string(), "dry_run": false }),
                ))
            })
            .await
    }

    pub(crate) async fn accept_web_email(
        State(st): State<Self>,
        rid: Rid,
        headers: HeaderMap,
        body: Bytes,
    ) -> Response {
        finish(
            &rid,
            Self::pending_web_email_inner(&st, &headers, &body, true).await,
        )
    }

    pub(crate) async fn decline_web_email(
        State(st): State<Self>,
        rid: Rid,
        headers: HeaderMap,
        body: Bytes,
    ) -> Response {
        finish(
            &rid,
            Self::pending_web_email_inner(&st, &headers, &body, false).await,
        )
    }

    /// `POST /v2/web/emails/accept` and `POST /v2/web/emails/decline`: the
    /// person a pending entry names accepts it, journalled as
    /// `web.email_accepted`, or removes it, journalled as
    /// `web.email_removed`, from a console session they already have; both
    /// answer the entry as it stood after (the operator's decision of
    /// 2026-11-19, ADR-0045 d2's note).
    async fn pending_web_email_inner(
        st: &Self,
        headers: &HeaderMap,
        body: &Bytes,
        accept: bool,
    ) -> Result<Response, ApiError> {
        st.require_writes_open()?;
        acting(headers, None)?;
        let idem = idempotency_key(headers)?;
        let caller = std::sync::Arc::new(st.console_caller(headers).await?);
        let acting: crate::Acting<'static> = crate::Acting::Session(caller.clone());
        let digest = crate::console::act_digest("", body);
        let act = if accept {
            "web.email_accepted"
        } else {
            "web.email_declined"
        };
        let claim = match st.claim(&caller, act, &idem, &digest).await? {
            crate::console::Claimed::Replayed(replayed) => return Ok(replayed),
            crate::console::Claimed::Act(claim) => claim,
        };
        let req: RemoveBody = parse_json(headers, body)?;
        if req.keep_an_admin.is_some() {
            return Err(
                ApiError::validation("keep_an_admin is the admin's removal's alone")
                    .with_details(json!({ "field": "/keep_an_admin" })),
            );
        }
        let admin = match (accept, req.admin) {
            (true, Some(admin)) => admin,
            (true, None) => {
                return Err(ApiError::validation(
                    "admin is required: the admin flag of the entry as the person reviewed it",
                )
                .with_details(json!({ "field": "/admin" })));
            }
            (false, None) => false,
            (false, Some(_)) => {
                return Err(ApiError::validation("admin is the accept's alone")
                    .with_details(json!({ "field": "/admin" })));
            }
        };
        let email = email_field(req.email.as_deref())?;
        let st = st.clone();
        claim
            .run(async move {
                let entry = retry_chain(|| async {
                    if accept {
                        st.app
                            .accept_web_email(acting.bearer(), &email, admin)
                            .await
                    } else {
                        st.app.decline_web_email(acting.bearer(), &email).await
                    }
                })
                .await
                .map_err(|e| {
                    crate::console::ActFailure::first(map_app_error(e, ErrorContext::Write))
                })?;
                Ok(crate::console::Acted::new(
                    StatusCode::OK,
                    entry_json(&entry),
                ))
            })
            .await
    }
}
