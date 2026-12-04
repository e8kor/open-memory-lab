//! A JSON body that repeats a member is refused before it is read, on every
//! surface the HTTP transport parses JSON from: `/v2` as `request.validation`
//! naming the member's JSON Pointer, `/mcp` as JSON-RPC `-32600` carrying the
//! same, and `POST /oauth/register` as `invalid_client_metadata` (ADR-0079,
//! note of 2026-12-03; #354). Over the in-memory doubles. Each test is named
//! after the sentence it proves.

mod support;

use std::sync::atomic::{AtomicU64, Ordering};

use axum::Router;
use axum::body::{Body, to_bytes};
use axum::http::{Request, StatusCode, header};
use serde_json::Value;
use tower::ServiceExt as _;

use oml_app::App;
use oml_app::domain::name::Name;
use oml_app::domain::oauth::Issuer;
use oml_app::doubles::{FixedClock, MarkerScanner, MemSigner, MemStore, SeqIdGen};
use oml_app::ports::JournalStore as _;
use oml_app::types::BootstrapRequest;

use support::{SEED, state};

const ISSUER: &str = "https://oml.example.com";

fn fresh_idempotency_key() -> String {
    static SENT: AtomicU64 = AtomicU64::new(0);
    format!("duplicate-members-{}", SENT.fetch_add(1, Ordering::Relaxed))
}

struct World {
    store: MemStore,
    router: Router,
    tenant: uuid::Uuid,
    admin: String,
}

async fn world() -> World {
    let store = MemStore::new();
    let app = App::new(
        store.clone(),
        MemSigner::new(SEED),
        FixedClock::new(),
        SeqIdGen::new(),
        MarkerScanner::default(),
    )
    .with_oauth_issuer(Issuer::parse(ISSUER).expect("a public origin"));
    let boot = app
        .bootstrap_tenant(&BootstrapRequest {
            tenant_name: Name::parse("acme").expect("a name"),
            admin_key_name: Name::parse("acme-admin").expect("a name"),
            admin_principal: "acme-admin".to_owned(),
        })
        .await
        .expect("bootstrap");
    World {
        router: state(&store, app).into_router(),
        tenant: boot.tenant_id,
        admin: boot.admin_key.value,
        store,
    }
}

impl World {
    /// A POST of `raw`, sent byte for byte, as `application/json`.
    async fn post_raw(&self, path: &str, bearer: Option<&str>, raw: &str) -> (StatusCode, Value) {
        let mut request = Request::post(path)
            .header(header::CONTENT_TYPE, "application/json")
            .header("idempotency-key", fresh_idempotency_key());
        if let Some(bearer) = bearer {
            request = request.header(header::AUTHORIZATION, format!("Bearer {bearer}"));
        }
        let response = self
            .router
            .clone()
            .oneshot(request.body(Body::from(raw.to_owned())).expect("a request"))
            .await
            .expect("an answer");
        let status = response.status();
        let bytes = to_bytes(response.into_body(), usize::MAX)
            .await
            .expect("a body");
        (
            status,
            serde_json::from_slice(&bytes).unwrap_or(Value::Null),
        )
    }

    async fn head_seq(&self) -> u64 {
        self.store
            .chain_head(self.tenant)
            .await
            .expect("head")
            .expect("a chain")
            .seq
    }
}

/// The issue's own case: two expiries, the earlier one past, issue no key
/// and journal nothing; the refusal names `/expiry`.
#[tokio::test]
async fn a_key_issuance_that_repeats_its_expiry_is_refused_naming_the_member_and_journals_nothing()
{
    let w = world().await;
    let before = w.head_seq().await;
    let (status, body) = w
        .post_raw(
            "/v2/keys",
            Some(&w.admin),
            r#"{"role":"reader","name":"twice","grants":[{"workspace":"universe","role":"reader"}],
                "expiry":"2000-01-01T00:00:00Z","expiry":"2999-01-01T00:00:00Z"}"#,
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(body["error"]["code"], "request.validation", "{body}");
    assert_eq!(body["error"]["details"]["field"], "/expiry", "{body}");
    assert_eq!(body["error"]["details"]["reason"], "duplicate_member");
    assert!(
        body["error"]["message"]
            .as_str()
            .is_some_and(|m| m.contains("/expiry")),
        "{body}"
    );
    assert_eq!(w.head_seq().await, before, "nothing is journalled");
}

/// A member repeated inside an array's object is named by its whole JSON
/// Pointer, and a member name holding `/` or `~` is escaped as RFC 6901 says.
#[tokio::test]
async fn a_nested_repeated_member_is_named_by_its_json_pointer() {
    let w = world().await;
    let (status, body) = w
        .post_raw(
            "/v2/keys",
            Some(&w.admin),
            r#"{"role":"reader","name":"nested","grants":[{"workspace":"universe","role":"reader","role":"admin"}]}"#,
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(
        body["error"]["details"]["field"], "/grants/0/role",
        "{body}"
    );

    let (status, body) = w
        .post_raw(
            "/v2/keys",
            Some(&w.admin),
            r#"{"role":"reader","name":"escaped","a/b~c":1,"a/b~c":2}"#,
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(body["error"]["details"]["field"], "/a~1b~0c", "{body}");
}

/// A JSON-RPC message that repeats a member, here a tool argument, is
/// refused as an invalid request whose data names the member.
#[tokio::test]
async fn an_mcp_message_that_repeats_a_member_is_an_invalid_request_naming_the_member() {
    let w = world().await;
    let (status, body) = w
        .post_raw(
            "/mcp",
            Some(&w.admin),
            r#"{"jsonrpc":"2.0","id":7,"method":"tools/call",
                "params":{"name":"oml_read","arguments":{"query":"a","query":"b"}}}"#,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["error"]["code"], -32600, "{body}");
    assert_eq!(
        body["error"]["data"]["code"], "request.validation",
        "{body}"
    );
    assert_eq!(
        body["error"]["data"]["field"], "/params/arguments/query",
        "{body}"
    );
    assert_eq!(body["error"]["data"]["reason"], "duplicate_member");
}

/// A client registration that repeats a member registers no client.
#[tokio::test]
async fn a_client_registration_that_repeats_a_member_is_invalid_client_metadata() {
    let w = world().await;
    let (status, body) = w
        .post_raw(
            "/oauth/register",
            None,
            r#"{"client_name":"Claude","client_name":"Other",
                "redirect_uris":["https://claude.ai/api/mcp/auth_callback"],
                "token_endpoint_auth_method":"none"}"#,
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(body["error"], "invalid_client_metadata", "{body}");
    assert!(
        body["error_description"]
            .as_str()
            .is_some_and(|d| d.contains("/client_name")),
        "{body}"
    );
}

/// The same bodies without the repeat are read: the refusal is the repeat's.
#[tokio::test]
async fn the_same_key_issuance_without_the_repeat_issues_the_key() {
    let w = world().await;
    let (status, body) = w
        .post_raw(
            "/v2/keys",
            Some(&w.admin),
            r#"{"role":"reader","name":"once","grants":[{"workspace":"universe","role":"reader"}],
                "expiry":"2999-01-01T00:00:00Z"}"#,
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
}
