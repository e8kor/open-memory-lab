//! `POST /v2/workspaces/{workspace}/export-allowance` over the in-memory
//! doubles claims its `Idempotency-Key` before it acts: a resubmission
//! under the same key and request replays the first answer with
//! `Idempotency-Replay: true` and journals no second act, and the same key
//! on another request is refused `idempotency.digest_mismatch` (ADR-0084
//! I9's note of 2026-12-03; ADR-0070 d3 layer 4, d5; review finding
//! admin-9). Each test is named after the sentence it proves.

mod support;

use axum::Router;
use axum::body::{Body, to_bytes};
use axum::http::{HeaderMap, Request, StatusCode, header};
use serde_json::{Value, json};
use tower::ServiceExt as _;

use oml_app::domain::event_types;
use oml_app::domain::name::Name;
use oml_app::doubles::MemStore;
use oml_app::ports::JournalStore as _;
use oml_app::types::BootstrapRequest;

use support::{app, state};

async fn send(
    router: &Router,
    bearer: &str,
    key: &str,
    body: &Value,
) -> (StatusCode, HeaderMap, Value) {
    let request = Request::post("/v2/workspaces/crew/export-allowance")
        .header(header::AUTHORIZATION, format!("Bearer {bearer}"))
        .header("idempotency-key", key)
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(body.to_string()))
        .expect("a request");
    let response = router.clone().oneshot(request).await.expect("an answer");
    let status = response.status();
    let headers = response.headers().clone();
    let bytes = to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("a body");
    (
        status,
        headers,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

#[tokio::test]
async fn an_export_allowance_replays_under_the_same_key_and_refuses_the_key_on_another_request() {
    let store = MemStore::new();
    let app = app(&store);
    let boot = app
        .bootstrap_tenant(&BootstrapRequest {
            tenant_name: Name::parse("acme").expect("a name"),
            admin_key_name: Name::parse("acme-admin").expect("a name"),
            admin_principal: "acme-admin".to_owned(),
        })
        .await
        .expect("bootstrap");
    let admin = boot.admin_key.value.clone();
    app.create_workspace(
        &admin,
        &Name::parse("crew").expect("a name"),
        Some(boot.root_workspace_id.into()),
        None,
    )
    .await
    .expect("crew");
    support::admin_counts(&app, &admin).await;
    let router = state(&store, app).into_router();
    let acts = || async {
        store
            .events_range(boot.tenant_id, 1, 10_000)
            .await
            .expect("journal")
            .iter()
            .filter(|e| e.envelope.event_type == event_types::ADMIN_ACT)
            .count()
    };
    let before = acts().await;
    let body = json!({ "until": "2099-01-01T00:00:00Z", "reason": "a move" });
    let (status, headers, first) = send(&router, &admin, "a-1", &body).await;
    assert_eq!(status, StatusCode::OK, "{first}");
    assert!(headers.get("idempotency-replay").is_none());
    let (status, headers, again) = send(&router, &admin, "a-1", &body).await;
    assert_eq!(status, StatusCode::OK, "{again}");
    assert!(
        headers
            .get("idempotency-replay")
            .is_some_and(|v| v == "true"),
        "the resubmission is a replay"
    );
    assert_eq!(again, first);
    assert_eq!(acts().await, before + 1, "one act");
    let (status, _, refused) = send(
        &router,
        &admin,
        "a-1",
        &json!({ "until": "2098-01-01T00:00:00Z", "reason": "a move" }),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{refused}");
    assert_eq!(refused["error"]["code"], "idempotency.digest_mismatch");
    assert_eq!(acts().await, before + 1, "still one act");
}
