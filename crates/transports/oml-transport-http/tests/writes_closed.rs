//! While the lead's writes are closed, every answer says so and every
//! refused write says why and what the operator does (ADR-0002, the note of
//! 2026-12-05, d7k): the `OML-Writes-Closed` header on every answer,
//! authenticated or not, and `system.unavailable` keeping `details.reason:
//! fork_check_failed` beside `details.cause`, `details.detail` and
//! `details.remedy`, on the API and on `/mcp` alike.

mod support;

use axum::Router;
use axum::body::{Body, to_bytes};
use axum::http::{HeaderMap, Request, StatusCode, header};
use serde_json::{Value, json};
use tower::ServiceExt as _;

use oml_app::app::{WritesClosed, WritesClosedCause};
use oml_app::domain::name::Name;
use oml_app::doubles::MemStore;
use oml_app::types::BootstrapRequest;
use oml_transport_http::{ApiState, DbPing};

use support::{TestApp, app, ping};

const HEADER: &str = "oml-writes-closed";

/// d7k's table: each cause and detail, and its sentence.
const TABLE: &[(WritesClosedCause, Option<&str>, &str)] = &[
    (
        WritesClosedCause::ForkCheckFailed,
        None,
        "Writes are paused: the stored journal does not match its last signed head. Reading continues. The operator follows the runbook \"Fork check failing\" before any restart.",
    ),
    (
        WritesClosedCause::ForkCheckFailed,
        Some("chain_unverified"),
        "Writes are paused: a check of the journal found an event that does not verify. Reading continues. The operator runs `oml audit verify-chain` to find the first event that fails, and restores from a backup taken before it.",
    ),
    (
        WritesClosedCause::JournalKeyChanged,
        Some("no_previous_key"),
        "Writes are paused: the journal signing key changed and the previous key is not set. Reading continues. The operator runs `oml admin journal-key rotate` with the old keyring, sets the two settings it prints, and restarts the server.",
    ),
    (
        WritesClosedCause::JournalKeyChanged,
        Some("previous_key_mismatch"),
        "Writes are paused: the previous journal key that is set did not sign this journal. Reading continues. The operator sets `journal.previous_public_key` to the key that signed it, or restores that keyring, and restarts the server.",
    ),
    (
        WritesClosedCause::JournalKeyChanged,
        Some("cross_sig_invalid"),
        "Writes are paused: the previous journal key's cross-signature is missing or does not name the current key. Reading continues. The operator runs `oml admin journal-key rotate` again for the current keyring, sets both settings it prints, and restarts the server.",
    ),
    (
        WritesClosedCause::JournalKeyChanged,
        Some("previous_chain_unverified"),
        "Writes are paused: the journal does not verify under the previous key, so the new key does not sign on it. Reading continues. The operator runs `oml audit verify-chain` to find the first event that fails, and restores from a backup taken before it.",
    ),
];

struct Rig {
    app: std::sync::Arc<TestApp>,
    router: Router,
    admin: String,
}

/// A tenant on a lead whose start passed: writes open.
async fn rig() -> Rig {
    let store = MemStore::new();
    let app = app(&store);
    let boot = app
        .bootstrap_tenant(&BootstrapRequest {
            tenant_name: Name::parse("acme").expect("a name"),
            admin_key_name: Name::parse("root-admin").expect("a name"),
            admin_principal: "acme-admin".to_owned(),
        })
        .await
        .expect("bootstrap");
    let app = std::sync::Arc::new(app);
    let db: DbPing = ping();
    let router =
        ApiState::new(std::sync::Arc::clone(&app), store.clone(), db, true, None).into_router();
    Rig {
        app,
        router,
        admin: boot.admin_key.value,
    }
}

async fn send(router: &Router, request: Request<Body>) -> (StatusCode, HeaderMap, Value) {
    let response = router
        .clone()
        .oneshot(request)
        .await
        .expect("the router answers");
    let status = response.status();
    let headers = response.headers().clone();
    let body = to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("a body");
    let body = serde_json::from_slice(&body).unwrap_or(Value::Null);
    (status, headers, body)
}

fn get(path: &str, key: Option<&str>) -> Request<Body> {
    let mut request = Request::get(path);
    if let Some(key) = key {
        request = request.header(header::AUTHORIZATION, format!("Bearer {key}"));
    }
    request.body(Body::empty()).expect("a request")
}

fn write(key: &str, n: usize) -> Request<Body> {
    Request::post("/v1/memories")
        .header(header::AUTHORIZATION, format!("Bearer {key}"))
        .header(header::CONTENT_TYPE, "application/json")
        .header("idempotency-key", format!("closed-write-{n}"))
        .body(Body::from(
            json!({"text": "the deploy runs at noon", "origin": {"kind": "user"}}).to_string(),
        ))
        .expect("a request")
}

fn mcp_write(key: &str, n: usize) -> Request<Body> {
    Request::post("/mcp")
        .header(header::AUTHORIZATION, format!("Bearer {key}"))
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(
            json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call",
                   "params": {"name": "oml_write", "arguments": {
                       "text": "the deploy runs at noon",
                       "idempotency_key": format!("closed-mcp-{n}")}}})
            .to_string(),
        ))
        .expect("a request")
}

/// The requests a lead answers with writes closed: the probes, an
/// authenticated read, an unauthenticated call, an unknown path, a refused
/// write and a `/mcp` call.
fn every_kind_of_request(admin: &str, n: usize) -> Vec<(String, Request<Body>)> {
    vec![
        ("readyz".to_owned(), get("/readyz", None)),
        ("healthz".to_owned(), get("/healthz", None)),
        ("whoami".to_owned(), get("/v2/whoami", Some(admin))),
        ("unauthenticated".to_owned(), get("/v2/whoami", None)),
        (
            "wrong key".to_owned(),
            get("/v2/whoami", Some("oml_not_a_key")),
        ),
        ("unknown path".to_owned(), get("/v2/no-such-route", None)),
        ("write".to_owned(), write(admin, n)),
        ("mcp".to_owned(), mcp_write(admin, n)),
    ]
}

#[tokio::test]
async fn every_answer_carries_the_writes_closed_header_while_writes_are_closed() {
    let rig = rig().await;
    for (what, request) in every_kind_of_request(&rig.admin, 0) {
        let (_, headers, _) = send(&rig.router, request).await;
        assert!(headers.get(HEADER).is_none(), "{what}: writes are open");
    }
    rig.app.close_writes(WritesClosed {
        cause: WritesClosedCause::JournalKeyChanged,
        detail: Some("no_previous_key"),
    });
    for (what, request) in every_kind_of_request(&rig.admin, 1) {
        let (status, headers, _) = send(&rig.router, request).await;
        assert_eq!(
            headers.get(HEADER).and_then(|v| v.to_str().ok()),
            Some("journal_key_changed; detail=no_previous_key"),
            "{what} ({status})"
        );
    }
    // The header follows the one state: open again, it is gone.
    rig.app.set_writes_open(true);
    for (what, request) in every_kind_of_request(&rig.admin, 2) {
        let (_, headers, _) = send(&rig.router, request).await;
        assert!(
            headers.get(HEADER).is_none(),
            "{what}: writes are open again"
        );
    }
}

#[tokio::test]
async fn the_writes_closed_header_leaves_out_a_null_detail() {
    // A start whose fork check failed closes writes with no detail.
    let store = MemStore::new();
    let router = ApiState::new(
        std::sync::Arc::new(app(&store)),
        store.clone(),
        ping(),
        false,
        None,
    )
    .into_router();
    let (_, headers, _) = send(&router, get("/readyz", None)).await;
    assert_eq!(
        headers.get(HEADER).and_then(|v| v.to_str().ok()),
        Some("fork_check_failed")
    );
    // Each row of the table: the detail where there is one, else nothing.
    let rig = rig().await;
    for (cause, detail, _) in TABLE {
        rig.app.close_writes(WritesClosed {
            cause: *cause,
            detail: *detail,
        });
        let (_, headers, _) = send(&rig.router, get("/healthz", None)).await;
        let expected = match detail {
            Some(detail) => format!("{}; detail={detail}", cause.as_str()),
            None => cause.as_str().to_owned(),
        };
        assert_eq!(
            headers.get(HEADER).and_then(|v| v.to_str().ok()),
            Some(expected.as_str())
        );
    }
}

#[tokio::test]
async fn a_refused_write_carries_the_remedy_for_its_detail() {
    let rig = rig().await;
    for (n, (cause, detail, sentence)) in TABLE.iter().enumerate() {
        rig.app.close_writes(WritesClosed {
            cause: *cause,
            detail: *detail,
        });
        let expected = json!({
            "reason": "fork_check_failed",
            "cause": cause.as_str(),
            "detail": detail,
            "remedy": sentence,
        });
        let (status, _, body) = send(&rig.router, write(&rig.admin, n)).await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{body}");
        assert_eq!(body["error"]["code"], "system.unavailable", "{body}");
        assert_eq!(body["error"]["details"], expected, "{body}");
        // The MCP tool error carries the same details.
        let (status, _, body) = send(&rig.router, mcp_write(&rig.admin, n)).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let result = &body["result"];
        assert_eq!(result["isError"], true, "{body}");
        let error = &result["structuredContent"]["error"];
        assert_eq!(error["code"], "system.unavailable", "{body}");
        assert_eq!(error["details"], expected, "{body}");
    }
    // A seal refused inside the app, past the route's own check, names the
    // same details: the app's one state carries the cause.
    let closed = WritesClosed {
        cause: WritesClosedCause::JournalKeyChanged,
        detail: Some("cross_sig_invalid"),
    };
    rig.app.close_writes(closed);
    let refused = oml_transport_http::error::map_app_error(
        oml_app::types::AppError::WritesClosed(closed),
        oml_transport_http::error::ErrorContext::Write,
    );
    assert_eq!(
        refused.error_object()["details"],
        json!({
            "reason": "fork_check_failed",
            "cause": "journal_key_changed",
            "detail": "cross_sig_invalid",
            "remedy": TABLE[4].2,
        })
    );
}
