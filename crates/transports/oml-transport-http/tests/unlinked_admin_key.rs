//! An admin key the first start of v0.8.6 suspended as unlinked, over HTTP
//! (ADR-0097 d21, d22, the production migration): it reaches `GET
//! /v2/whoami`, `POST /v2/keys/self/link` and `POST /v2/keys/self/convert`
//! for the upgrade window's thirty days, and nothing else. Over the
//! in-memory doubles, with a clock the tests move. Each test is named after
//! the sentence it proves.

mod support;

use std::sync::atomic::{AtomicU64, Ordering};

use axum::Router;
use axum::body::{Body, to_bytes};
use axum::http::{Method, Request, StatusCode, header};
use serde_json::{Value, json};
use tower::ServiceExt as _;

use oml_app::App;
use oml_app::domain::name::Name;
use oml_app::doubles::{FixedClock, MarkerScanner, MemSigner, MemStore, SeqIdGen};
use oml_app::types::BootstrapRequest;
use oml_transport_http::ROUTES;

use support::{SEED, state};

const DAY: u64 = 86_400;

/// The routes an admin key suspended as unlinked still reaches.
const ADMITTED: &[(&str, &str)] = &[
    ("GET", "/v2/whoami"),
    ("POST", "/v2/keys/self/link"),
    ("POST", "/v2/keys/self/convert"),
];

/// The probes, which read no key and answer anyone.
const PROBES: &[(&str, &str)] = &[("GET", "/healthz"), ("GET", "/readyz")];

/// An `Idempotency-Key` no other request of the suite sends.
fn fresh_idempotency_key() -> String {
    static SENT: AtomicU64 = AtomicU64::new(0);
    format!(
        "unlinked-admin-key-{}",
        SENT.fetch_add(1, Ordering::Relaxed)
    )
}

struct World {
    router: Router,
    clock: FixedClock,
    /// The bootstrap admin key, suspended as unlinked by the first start.
    suspended: String,
}

/// A tenant whose bootstrap admin key stands with no accepted link, as a
/// key from before v0.8.6 does, beside alice's linked admin key; the first
/// start's sweep has suspended the bootstrap key as unlinked.
async fn world() -> World {
    let store = MemStore::new();
    let clock = FixedClock::new();
    let app = App::new(
        store.clone(),
        MemSigner::new(SEED),
        clock.clone(),
        SeqIdGen::new(),
        MarkerScanner::default(),
    );
    let boot = app
        .bootstrap_tenant(&BootstrapRequest {
            tenant_name: Name::parse("acme").expect("a name"),
            admin_key_name: Name::parse("deployer").expect("a name"),
            admin_principal: "deployer".to_owned(),
        })
        .await
        .expect("bootstrap");
    support::linked_admin_key(&app, &boot.admin_key.value, "alice", "alice-laptop").await;
    let sweep = app
        .suspend_unlinked_admin_keys(&[boot.tenant_id])
        .await
        .expect("the first start's sweep");
    assert_eq!(
        sweep.suspended, 1,
        "the bootstrap key alone stands unlinked"
    );
    World {
        router: state(&store, app).into_router(),
        clock,
        suspended: boot.admin_key.value,
    }
}

impl World {
    async fn call(
        &self,
        method: Method,
        path: &str,
        bearer: &str,
        body: Option<&Value>,
    ) -> (StatusCode, Value) {
        let mut request = Request::builder()
            .method(method)
            .uri(path)
            .header(header::AUTHORIZATION, format!("Bearer {bearer}"));
        if body.is_some() {
            request = request
                .header("idempotency-key", fresh_idempotency_key())
                .header(header::CONTENT_TYPE, "application/json");
        }
        let request = request
            .body(body.map_or_else(Body::empty, |b| Body::from(b.to_string())))
            .expect("a request");
        let response = self
            .router
            .clone()
            .oneshot(request)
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

    async fn whoami(&self) -> (StatusCode, Value) {
        self.call(Method::GET, "/v2/whoami", &self.suspended, None)
            .await
    }
}

/// `GET /v2/whoami` answers `200` for an admin key suspended as unlinked,
/// naming its role and `used_by`, with and without the person block: the
/// deployer reads it before it converts the key (ADR-0097 d21, the
/// production migration; the v0.8.6 deployer rehearsal).
#[tokio::test]
async fn whoami_answers_an_admin_key_suspended_as_unlinked_with_its_role_and_used_by() {
    let w = world().await;
    for path in ["/v2/whoami", "/v2/whoami?person=false"] {
        let (status, me) = w.call(Method::GET, path, &w.suspended, None).await;
        assert_eq!(status, StatusCode::OK, "{path}: {me}");
        assert_eq!(me["role"], "admin", "{path}: {me}");
        assert_eq!(me["name"], "deployer", "{path}: {me}");
        assert_eq!(me["used_by"], "person", "{path}: {me}");
    }
}

/// Past the upgrade window's thirty days the unlinked key's one route is
/// closed too: whoami refuses it `auth.invalid` with `suspended`, as every
/// other route does (ADR-0097 d21, the production migration).
#[tokio::test]
async fn whoami_refuses_an_admin_key_suspended_as_unlinked_past_its_thirty_days() {
    let w = world().await;
    let (status, me) = w.whoami().await;
    assert_eq!(status, StatusCode::OK, "{me}");
    w.clock.advance(31 * DAY);
    let (status, refused) = w.whoami().await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{refused}");
    assert_eq!(refused["error"]["code"], "auth.invalid", "{refused}");
    assert_eq!(refused["error"]["details"]["reason"], "suspended");
}

/// Every other route the router serves, and `/mcp`, refuses an admin key
/// suspended as unlinked: none answers it a success, and each refuses it
/// `auth.invalid` with `suspended`, unless it refused the request's shape
/// before reading any key or, as an operator route, takes no key at all
/// (ADR-0097 d21, d22; ADR-0002 d7i).
#[tokio::test]
async fn an_admin_key_suspended_as_unlinked_is_refused_on_every_other_route() {
    let w = world().await;
    let any = uuid::Uuid::from_u128(0xA5);
    let mut suspended = 0;
    let mut otherwise = Vec::new();
    for &(method, path) in ROUTES {
        if ADMITTED.contains(&(method, path)) || PROBES.contains(&(method, path)) {
            continue;
        }
        let concrete: String = path
            .split('/')
            .map(|segment| {
                if segment.starts_with('{') {
                    any.to_string()
                } else {
                    segment.to_owned()
                }
            })
            .collect::<Vec<_>>()
            .join("/");
        let verb = Method::from_bytes(method.as_bytes()).expect("a method");
        let sent = (verb != Method::GET).then(|| json!({}));
        let (status, body) = w.call(verb, &concrete, &w.suspended, sent.as_ref()).await;
        assert!(
            !status.is_success(),
            "{method} {path} answered the suspended key {status}: {body}"
        );
        let code = body["error"]["code"].as_str().unwrap_or_default();
        let reason = body["error"]["details"]["reason"].as_str();
        match (status, code, reason) {
            (StatusCode::UNAUTHORIZED, "auth.invalid", Some("suspended")) => suspended += 1,
            // The request's shape, refused before any key is read.
            (StatusCode::BAD_REQUEST, "request.validation", _)
            | (StatusCode::UNSUPPORTED_MEDIA_TYPE, "request.unsupported_media", _) => {}
            // An operator route takes the operator's token and no key.
            (StatusCode::UNAUTHORIZED, "auth.invalid", Some("operator_route_takes_no_key"))
                if path.starts_with("/v2/operator/") => {}
            // The journal-key routes take the deployment token alone and
            // refuse every key (ADR-0002 d7i).
            (StatusCode::FORBIDDEN, "access.verb_ceiling", Some("deployment_token_only"))
                if path.starts_with("/v2/operator/journal-key") => {}
            _ => otherwise.push(format!("{method} {path}: {status} {body}")),
        }
    }
    assert_eq!(otherwise, Vec::<String>::new());
    assert!(suspended > 50, "most routes read the key: {suspended}");
    let (status, body) = w
        .call(
            Method::POST,
            "/mcp",
            &w.suspended,
            Some(&json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" })),
        )
        .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "/mcp: {body}");
    assert_eq!(body["error"]["details"]["reason"], "suspended", "{body}");
}

/// `GET /v2/whoami` answers a bearer admin key whose link waits on its
/// person, the admission the doc of `key_of_value_admitting` names and
/// `link-self` needs, while every other route still refuses it
/// `link_pending` (ADR-0097 d21, d22; review finding hotfix087-1).
#[tokio::test]
async fn whoami_answers_an_admin_key_whose_link_waits_and_other_routes_refuse_it_link_pending() {
    let store = MemStore::new();
    let app = support::app(&store);
    let boot = app
        .bootstrap_tenant(&BootstrapRequest {
            tenant_name: Name::parse("acme").expect("a name"),
            admin_key_name: Name::parse("deployer").expect("a name"),
            admin_principal: "deployer".to_owned(),
        })
        .await
        .expect("bootstrap");
    let (entry, _) = app
        .allow_web_email(
            boot.admin_key.value.as_str(),
            &oml_app::types::WebEmailRequest {
                email: oml_app::domain::web::Email::parse("alice@example.com").expect("an email"),
                user: Name::parse("alice").expect("a name"),
                admin: true,
            },
        )
        .await
        .expect("alice's admin entry");
    app.web_ensure_keys(&entry).await.expect("alice's keys");
    let waiting = app
        .issue_key(
            boot.admin_key.value.as_str(),
            &oml_app::types::IssueKeyRequest {
                profile: None,
                role: oml_app::domain::Role::Admin,
                name: Name::parse("alice-laptop").expect("a name"),
                principal: "alice".to_owned(),
                used_by: Some(oml_app::domain::UsedBy::Person),
                default_workspace: None,
                crew: None,
                grants: Vec::new(),
                connect_code: false,
                user: None,
                guardrail_scope: None,
                expiry: None,
                requests_per_minute: None,
                person: Some(Name::parse("alice").expect("a name")),
                create_workspaces: Vec::new(),
                binding: None,
            },
        )
        .await
        .expect("an admin key whose link waits on alice");
    let w = World {
        router: state(&store, app).into_router(),
        clock: FixedClock::new(),
        suspended: waiting.value,
    };
    let (status, me) = w.whoami().await;
    assert_eq!(status, StatusCode::OK, "{me}");
    assert_eq!(me["role"], "admin", "{me}");
    assert_eq!(me["name"], "alice-laptop", "{me}");
    for path in ["/v2/keys", "/v2/admin/rescan"] {
        let (status, refused) = w.call(Method::GET, path, &w.suspended, None).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{path}: {refused}");
        assert_eq!(
            refused["error"]["details"]["reason"], "link_pending",
            "{path}: {refused}"
        );
    }
}
