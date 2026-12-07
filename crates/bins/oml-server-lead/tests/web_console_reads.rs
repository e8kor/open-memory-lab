//! The reads the web console's pages open with, counted in store calls on
//! the lead's request line (ADR-0042 d14), and what they serve to whom
//! (ADR-0070 d5, d8; #286): `GET /v2/whoami` resolves its credential once
//! and reads the person block only when asked, and the Atlas's counted tree
//! serves the scope's offers beside its counts, as the offers operation
//! serves them to the same caller. Over the in-memory store, so it runs
//! without Postgres.

use std::sync::{Arc, Mutex};

use axum::Router;
use axum::body::{Body, to_bytes};
use axum::http::{Request, StatusCode, header};
use serde_json::Value;
use tower::ServiceExt as _;

use oml_app::App;
use oml_app::app::Capacity;
use oml_app::domain::access::Covers;
use oml_app::domain::name::{Name, Reference};
use oml_app::domain::web::{Email, capacity_credential};
use oml_app::domain::{MemoryKind, Role, UsedBy};
use oml_app::doubles::{FixedClock, MarkerScanner, MemSigner, MemStore, SeqIdGen};
use oml_app::types::{
    BootstrapRequest, GrantRequest, IssueKeyRequest, SubmitRequest, WebEmailRequest,
};
use oml_server_lead::log_subscriber;
use oml_server_lead::timed::Timed;
use oml_transport_http::ApiState;
use oml_transport_http::session::WebClient;
use oml_transport_http::traffic::ScopeObserver;

/// The web-client secret the lead and these calls share.
const SECRET: &str = "oml-web-client-secret-for-the-tests-0001";

#[derive(Clone, Default)]
struct Buf(Arc<Mutex<Vec<u8>>>);

impl std::io::Write for Buf {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        self.0.lock().expect("unpoisoned").extend_from_slice(b);
        Ok(b.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

type TestApp = App<Timed<MemStore>, MemSigner, FixedClock, SeqIdGen, MarkerScanner>;

fn app(store: &Timed<MemStore>) -> TestApp {
    App::new(
        store.clone(),
        MemSigner::new([3; 32]),
        FixedClock::new(),
        SeqIdGen::new(),
        MarkerScanner::default(),
    )
    .with_observer(Arc::new(ScopeObserver))
}

/// A lead that accepts oml-web's capacity credentials, its tenant's admin
/// key value, and the session token of `alice`, an admin entry, and of
/// `bob`, a person who is no admin.
struct Rig {
    router: Router,
    /// The lead's application, which the router serves, for seeding.
    app: Arc<TestApp>,
    admin: String,
    alice: String,
    bob: String,
}

async fn rig() -> Rig {
    let store = Timed::new(MemStore::new());
    // One application, so its ids never repeat across the seed.
    let lead = Arc::new(app(&store));
    let boot = lead
        .bootstrap_tenant(&BootstrapRequest {
            tenant_name: Name::parse("acme").expect("a name"),
            admin_key_name: Name::parse("root-admin").expect("a name"),
            admin_principal: "alice-admin".to_owned(),
        })
        .await
        .expect("bootstrap, outside any request");
    let sessions = &lead;
    let mut tokens = Vec::new();
    for (email, user, admin) in [
        ("alice@example.com", "alice", true),
        ("bob@example.com", "bob", false),
    ] {
        let (entry, _) = sessions
            .allow_web_email(
                boot.admin_key.value.as_str(),
                &WebEmailRequest {
                    email: Email::parse(email).expect("an email"),
                    user: Name::parse(user).expect("a user"),
                    admin,
                },
            )
            .await
            .expect("the entry is added");
        sessions
            .web_ensure_keys(&entry)
            .await
            .expect("the session keys");
        tokens.push(
            sessions
                .web_session_open(&entry, 3600, None)
                .await
                .expect("the session opens")
                .token,
        );
    }
    let router = ApiState::new(
        Arc::clone(&lead),
        store,
        Arc::new(|| Box::pin(async { true })),
        true,
        None,
    )
    .with_web_client(WebClient::new(Some(SECRET.to_owned()), None))
    .into_router();
    // Each key's first authentication of a day writes its authentication
    // row, one store call once a day (ADR-0097, answer 24; limits.md). The
    // counts below are a request's on any later authentication, so every
    // key the tests present authenticates once here, outside a request.
    for token in &tokens {
        let session = lead
            .web_session(token)
            .await
            .expect("a read")
            .expect("a live session");
        for capacity in [Capacity::Web, Capacity::Review, Capacity::Admin] {
            let _ = lead.web_caller(&session, capacity).await;
        }
    }
    lead.whoami(boot.admin_key.value.as_str())
        .await
        .expect("the admin key");
    let bob = tokens.pop().expect("bob's token");
    let alice = tokens.pop().expect("alice's token");
    Rig {
        router,
        app: lead,
        admin: boot.admin_key.value,
        alice,
        bob,
    }
}

/// One answer: its status, its body and its request line.
struct Answer {
    status: StatusCode,
    body: Value,
    line: Value,
}

impl Answer {
    fn store_calls(&self) -> u64 {
        self.line["store_calls"].as_u64().expect("a count")
    }
}

/// `GET path` with `bearer`, and the web client's secret where `web`.
async fn get(router: &Router, path: &str, bearer: &str, web: bool) -> Answer {
    send(router, Request::get(path), "", bearer, web).await
}

/// `request` with `body`, `bearer`, and the web client's secret where
/// `web`.
async fn send(
    router: &Router,
    request: axum::http::request::Builder,
    body: &str,
    bearer: &str,
    web: bool,
) -> Answer {
    let mut request = request
        .header(header::AUTHORIZATION, format!("Bearer {bearer}"))
        .header(header::CONTENT_TYPE, "application/json");
    if web {
        request = request.header("oml-web-client", SECRET);
    }
    let buf = Buf::default();
    let sink = buf.clone();
    let guard = tracing::subscriber::set_default(log_subscriber(move || sink.clone()));
    let response = router
        .clone()
        .oneshot(
            request
                .body(Body::from(body.to_owned()))
                .expect("a request"),
        )
        .await
        .expect("the router answers");
    let status = response.status();
    let bytes = to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("a body");
    drop(guard);
    let text = String::from_utf8(buf.0.lock().expect("unpoisoned").clone()).expect("UTF-8");
    let line = text
        .lines()
        .map(|l| serde_json::from_str::<Value>(l).expect("a JSON line"))
        .find(|l| l["event"] == "http_request")
        .expect("the request line");
    Answer {
        status,
        body: serde_json::from_slice(&bytes).unwrap_or(Value::Null),
        line,
    }
}

fn web(token: &str, capacity: &str) -> String {
    capacity_credential(token, capacity)
}

// ---------------------------------------------------------------------------
// GET /v2/whoami
// ---------------------------------------------------------------------------

/// The session check's `whoami`, without the person block: the record a
/// session key's caller reads, in the session gate's one call, which
/// reads the session, the key, its access and for `web` its root and the
/// person's own keys, and one more, the record's references. The gate
/// made six calls for `web` and four for `admin` before, and `whoami`
/// read the access and the root again (#286, #297).
#[tokio::test]
async fn whoami_without_the_person_block_reads_the_session_keys_access_once() {
    let rig = rig().await;
    for (capacity, gate, own) in [("web", 1, 1), ("admin", 1, 1)] {
        let me = get(
            &rig.router,
            "/v2/whoami?person=false",
            &web(&rig.alice, capacity),
            true,
        )
        .await;
        assert_eq!(me.status, StatusCode::OK, "{}", me.body);
        assert_eq!(me.body["name"], format!("alice-{capacity}"), "{}", me.body);
        assert!(me.body.get("person").is_none(), "{}", me.body);
        assert_eq!(me.store_calls(), gate + own, "{capacity}: {}", me.line);
    }
}

/// A session key's read without a body costs the gate's one store call
/// and the verb's own: its first resolution of the caller decides on the
/// access the gate read. Where one request resolves the caller twice, as
/// the counted tree with `offers=true` does, the second reads the access
/// again, and a request with a body reads it when its verb runs (#297).
#[tokio::test]
async fn a_session_keys_read_resolves_its_caller_on_the_gates_access_once_and_a_request_with_a_body_reads_it_again()
 {
    let rig = rig().await;
    // The admin read needs a person-linked admin key (ADR-0097 d16): the
    // bootstrap key links itself to alice, who accepts.
    {
        use oml_app::types::Bearer;
        let linked = rig
            .app
            .link_self(
                rig.admin.as_str(),
                &Name::parse("alice").expect("a name"),
                Some("the person holds this key"),
            )
            .await
            .expect("the self-link");
        let session = rig
            .app
            .web_session(&rig.alice)
            .await
            .expect("a read")
            .expect("alice's session");
        let web = rig
            .app
            .web_caller(&session, Capacity::Web)
            .await
            .expect("alice's console");
        rig.app
            .accept_key_link(Bearer::Session(&web), linked.key_id.into())
            .await
            .expect("alice accepts");
    }
    let admin = web(&rig.alice, "admin");
    let tree = get(
        &rig.router,
        "/v2/workspaces/universe/tree?counts=true",
        &admin,
        true,
    )
    .await;
    let offers = get(&rig.router, "/v2/workspaces/universe/offers", &admin, true).await;
    let both = get(
        &rig.router,
        "/v2/workspaces/universe/tree?counts=true&offers=true",
        &admin,
        true,
    )
    .await;
    assert_eq!(tree.status, StatusCode::OK, "{}", tree.body);
    assert_eq!(offers.status, StatusCode::OK, "{}", offers.body);
    assert_eq!(both.status, StatusCode::OK, "{}", both.body);
    // One gate call each; the tree and the offers read apart resolve the
    // caller once each on the gate's read, and together one of them reads
    // the admin key's access again: one call more than their own work.
    let own = (tree.store_calls() - 1) + (offers.store_calls() - 1);
    assert_eq!(both.store_calls(), 1 + own + 1, "{}", both.line);

    // The same search with and without the gate's read to decide on: the
    // key value resolves and reads its access (two calls), the session key
    // on a POST is resolved by the gate (one) and reads its access when
    // the verb runs (one more).
    // Each key reads under an open investigation of its own (ADR-0089 d10).
    let search = |inv: &serde_json::Value| {
        serde_json::json!({ "investigation": inv["investigation_id"] }).to_string()
    };
    let opened = |bearer: &str, web: bool| {
        let bearer = bearer.to_owned();
        let router = rig.router.clone();
        async move {
            let answer = send(
                &router,
                Request::post("/v2/admin/investigations"),
                r#"{"reason":"the store calls"}"#,
                &bearer,
                web,
            )
            .await;
            assert_eq!(answer.status, StatusCode::CREATED, "{}", answer.body);
            answer.body
        }
    };
    let (by_key, of_session) = (opened(&rig.admin, false).await, opened(&admin, true).await);
    let by_value = send(
        &rig.router,
        Request::post("/v2/admin/memories/search"),
        &search(&by_key),
        &rig.admin,
        false,
    )
    .await;
    let by_session = send(
        &rig.router,
        Request::post("/v2/admin/memories/search"),
        &search(&of_session),
        &admin,
        true,
    )
    .await;
    assert_eq!(by_value.status, StatusCode::OK, "{}", by_value.body);
    assert_eq!(by_session.status, StatusCode::OK, "{}", by_session.body);
    // The admin read's person gate reads a linked key's person off its
    // user root, one call, and a session's off its user, none (ADR-0097
    // d16). A tenant key linked to a person and bound to `tip` also needs
    // whether that person is disabled, so it reads as `latest` (ADR-0085
    // R7; #563): the key's resolution reads it with the key, no call more
    // (#587).
    assert_eq!(
        by_session.store_calls() + 1,
        by_value.store_calls(),
        "{} / {}",
        by_session.line,
        by_value.line
    );
}

/// A `<user>-web` session key's `whoami` says whether the key carries a denial, from the
/// access the gate already read: the calls the Keys page and the Start page
/// make cost the store calls they cost before the field, and a denial on
/// the key changes none of them (ADR-0070 d2, d8; #343).
#[tokio::test]
async fn whoami_names_a_denied_session_key_in_the_store_calls_it_already_makes() {
    let rig = rig().await;
    let calls = [
        ("/v2/whoami?person=false", "web"),
        ("/v2/whoami?person=false", "admin"),
        ("/v2/keys", "web"),
        ("/v2/whoami", "web"),
        ("/v2/whoami?start=true", "web"),
    ];
    let mut before = Vec::new();
    for (path, capacity) in calls {
        let answer = get(&rig.router, path, &web(&rig.alice, capacity), true).await;
        assert_eq!(answer.status, StatusCode::OK, "{path}: {}", answer.body);
        if path.starts_with("/v2/whoami") {
            // `alice-web` alone carries the member: `alice-admin` has none.
            let told = (capacity == "web").then_some(false);
            assert_eq!(
                answer.body.get("denied").and_then(Value::as_bool),
                told,
                "{path} as {capacity}: {}",
                answer.body
            );
        }
        before.push(answer.store_calls());
    }
    let denial = send(
        &rig.router,
        Request::post("/v2/keys/alice-web/denials").header("idempotency-key", "deny-alice-web"),
        r#"{"workspace":"universe"}"#,
        &rig.admin,
        false,
    )
    .await;
    assert_eq!(denial.status, StatusCode::CREATED, "{}", denial.body);
    let mut after = Vec::new();
    for (path, capacity) in calls {
        let answer = get(&rig.router, path, &web(&rig.alice, capacity), true).await;
        assert_eq!(answer.status, StatusCode::OK, "{path}: {}", answer.body);
        if path.starts_with("/v2/whoami") {
            let told = (capacity == "web").then_some(true);
            assert_eq!(
                answer.body.get("denied").and_then(Value::as_bool),
                told,
                "{path} as {capacity}: {}",
                answer.body
            );
        }
        after.push(answer.store_calls());
    }
    println!("store calls per call {calls:?}: before {before:?}, after {after:?}");
    assert_eq!(after, before, "a denial adds no store call to any read");
}

/// A key value's `whoami` without the person block: the key's lookup, its
/// access, the record's references, one read each (#286), and since v0.8.5
/// one read of a rotation's open grace, made for a bearer key alone
/// (ADR-0096 d13).
#[tokio::test]
async fn whoami_of_a_key_value_without_the_person_block_reads_each_row_once() {
    let rig = rig().await;
    let me = get(&rig.router, "/v2/whoami?person=false", &rig.admin, false).await;
    assert_eq!(me.status, StatusCode::OK, "{}", me.body);
    assert_eq!(me.body["name"], "root-admin", "{}", me.body);
    assert!(me.body.get("person").is_none(), "{}", me.body);
    assert_eq!(me.store_calls(), 4, "{}", me.line);
}

/// Without `person=false`, `whoami` serves the person block as it did, in
/// one resolution of the credential: the record's reads and the person's
/// own (their deletion request, their account's profile, which alone
/// puts an account outside the sign-up tenant under limits, ADR-0071 d5,
/// the keys an admin linked to them, ADR-0085 d16, and the sign-in emails
/// an admin added for them that wait on their acceptance, ADR-0045 d2's
/// note of 2026-11-19: one read more since v0.8.4).
#[tokio::test]
async fn whoami_serves_the_person_block_unless_asked_not_to_in_one_resolution() {
    let rig = rig().await;
    let me = get(&rig.router, "/v2/whoami", &web(&rig.alice, "web"), true).await;
    assert_eq!(me.status, StatusCode::OK, "{}", me.body);
    assert_eq!(me.body["person"]["user"], "alice", "{}", me.body);
    assert_eq!(me.body["person"]["under_quotas"], false, "{}", me.body);
    assert_eq!(me.body["person"]["deletion_requested_at"], Value::Null);
    assert!(me.body["person"].get("start").is_none(), "{}", me.body);
    assert_eq!(me.store_calls(), 1 + 1 + 4, "{}", me.line);
    let asked = get(
        &rig.router,
        "/v2/whoami?person=true",
        &web(&rig.alice, "web"),
        true,
    )
    .await;
    assert_eq!(asked.body, me.body);
    let started = get(
        &rig.router,
        "/v2/whoami?start=true",
        &web(&rig.alice, "web"),
        true,
    )
    .await;
    assert_eq!(started.status, StatusCode::OK, "{}", started.body);
    assert_eq!(
        started.body["person"]["start"]["connected"], false,
        "{}",
        started.body
    );
    // A tenant key names no person.
    let admin = get(&rig.router, "/v2/whoami", &rig.admin, false).await;
    assert_eq!(admin.body["person"], Value::Null, "{}", admin.body);
}

/// The person block goes to no one `whoami` refused before: a capacity
/// credential outside oml-web, a capacity the entry does not reach and an
/// unknown key are each `auth.invalid` whether or not the block is asked
/// for, and a person's credential reads only their own (#286: no
/// authority change).
#[tokio::test]
async fn the_person_block_is_refused_to_every_caller_whoami_refused_before() {
    let rig = rig().await;
    for query in ["", "?person=true", "?person=false", "?start=true"] {
        let path = format!("/v2/whoami{query}");
        for (bearer, web_client) in [
            (web(&rig.alice, "web"), false),
            (web(&rig.bob, "admin"), true),
            ("oml_not_a_real_key".to_owned(), false),
        ] {
            let refused = get(&rig.router, &path, &bearer, web_client).await;
            assert_eq!(
                refused.status,
                StatusCode::UNAUTHORIZED,
                "{path}: {}",
                refused.body
            );
            assert_eq!(
                refused.body["error"]["code"], "auth.invalid",
                "{}",
                refused.body
            );
            assert!(refused.body.get("person").is_none(), "{}", refused.body);
        }
        let bob = get(&rig.router, &path, &web(&rig.bob, "web"), true).await;
        assert_eq!(bob.status, StatusCode::OK, "{path}: {}", bob.body);
        assert_eq!(bob.body["name"], "bob-web", "{}", bob.body);
        if query != "?person=false" {
            assert_eq!(bob.body["person"]["user"], "bob", "{}", bob.body);
        }
    }
}

/// `person` is a boolean, and `start=true` reads the person block, so it
/// does not go with `person=false`: both refused by name.
#[tokio::test]
async fn whoami_refuses_a_person_flag_it_cannot_serve() {
    let rig = rig().await;
    for path in [
        "/v2/whoami?person=maybe",
        "/v2/whoami?person=false&start=true",
    ] {
        let refused = get(&rig.router, path, &rig.admin, false).await;
        assert_eq!(
            refused.status,
            StatusCode::BAD_REQUEST,
            "{path}: {}",
            refused.body
        );
        assert_eq!(
            refused.body["error"]["code"], "request.validation",
            "{}",
            refused.body
        );
    }
}

// ---------------------------------------------------------------------------
// GET /v2/workspaces/{workspace}/tree?counts=true&offers=true
// ---------------------------------------------------------------------------

/// The counted tree with `offers=true` serves the scope's offers exactly as
/// `GET /v2/workspaces/{workspace}/offers` serves them to the same caller,
/// beside the counts it serves without them, for an admin key value and
/// for each capacity of a session (#286: the admin Atlas's extra round).
#[tokio::test]
async fn the_counted_tree_serves_the_scopes_offers_as_the_offers_operation_does() {
    let rig = rig().await;
    for (bearer, web_client, scope) in [
        (rig.admin.clone(), false, "universe"),
        (web(&rig.alice, "admin"), true, "universe"),
        (web(&rig.alice, "review"), true, "alice"),
        (web(&rig.alice, "web"), true, "alice"),
    ] {
        let counted = get(
            &rig.router,
            &format!("/v2/workspaces/{scope}/tree?counts=true"),
            &bearer,
            web_client,
        )
        .await;
        let both = get(
            &rig.router,
            &format!("/v2/workspaces/{scope}/tree?counts=true&offers=true"),
            &bearer,
            web_client,
        )
        .await;
        let offers = get(
            &rig.router,
            &format!("/v2/workspaces/{scope}/offers"),
            &bearer,
            web_client,
        )
        .await;
        assert_eq!(counted.status, StatusCode::OK, "{}", counted.body);
        assert_eq!(both.status, StatusCode::OK, "{}", both.body);
        assert_eq!(offers.status, StatusCode::OK, "{}", offers.body);
        assert_eq!(both.body["items"], counted.body["items"], "{scope}");
        assert_eq!(both.body["truncated"], counted.body["truncated"]);
        assert_eq!(both.body["offers"], offers.body, "{scope}");
        assert!(counted.body.get("offers").is_none(), "{}", counted.body);
    }
}

/// A scope the caller cannot read answers the counted tree's refusal with
/// or without `offers=true`, and names no offers (#286: no authority
/// change).
#[tokio::test]
async fn the_counted_trees_offers_go_to_no_caller_the_tree_refuses() {
    let rig = rig().await;
    for offers in ["", "&offers=true"] {
        let refused = get(
            &rig.router,
            &format!("/v2/workspaces/alice/tree?counts=true{offers}"),
            &web(&rig.bob, "web"),
            true,
        )
        .await;
        assert_eq!(refused.status, StatusCode::NOT_FOUND, "{}", refused.body);
        assert_eq!(
            refused.body["error"]["code"], "access.not_found",
            "{}",
            refused.body
        );
        assert!(refused.body.get("offers").is_none(), "{}", refused.body);
    }
}

/// `offers` is a boolean, served only beside `counts=true`, whose whole
/// subtree has one scope: anything else is refused by name.
#[tokio::test]
async fn the_tree_refuses_offers_it_cannot_serve() {
    let rig = rig().await;
    for path in [
        "/v2/workspaces/universe/tree?offers=true",
        "/v2/workspaces/universe/tree?counts=false&offers=true",
        "/v2/workspaces/universe/tree?counts=true&offers=maybe",
    ] {
        let refused = get(&rig.router, path, &rig.admin, false).await;
        assert_eq!(
            refused.status,
            StatusCode::BAD_REQUEST,
            "{path}: {}",
            refused.body
        );
        assert_eq!(
            refused.body["error"]["code"], "request.validation",
            "{}",
            refused.body
        );
    }
}

/// Across every caller and scope of the rig, the counted tree with
/// `offers=true` serves exactly where both the counted tree and the offers
/// operation serve that caller, and then what each serves; wherever either
/// refuses, it is refused with the refusal of the one that refused (the
/// tree's first) and serves neither counts nor offers. An admin key on a
/// person's root is served by both, the admin key role reading every
/// workspace's structure and offers (#286: the field widens nothing).
#[tokio::test]
async fn the_counted_trees_offers_serve_only_where_the_tree_and_the_offers_operation_both_serve() {
    let rig = rig().await;
    let callers = [
        (rig.admin.clone(), false),
        (web(&rig.alice, "web"), true),
        (web(&rig.alice, "review"), true),
        (web(&rig.alice, "admin"), true),
        (web(&rig.bob, "web"), true),
        (web(&rig.bob, "review"), true),
    ];
    let (mut served, mut refused) = (0, 0);
    for (bearer, web_client) in &callers {
        for scope in ["universe", "alice", "bob", "nowhere"] {
            let at = |q: &str| format!("/v2/workspaces/{scope}/{q}");
            let tree = get(&rig.router, &at("tree?counts=true"), bearer, *web_client).await;
            let offers = get(&rig.router, &at("offers"), bearer, *web_client).await;
            let both = get(
                &rig.router,
                &at("tree?counts=true&offers=true"),
                bearer,
                *web_client,
            )
            .await;
            if tree.status == StatusCode::OK && offers.status == StatusCode::OK {
                served += 1;
                assert_eq!(both.status, StatusCode::OK, "{scope}: {}", both.body);
                assert_eq!(both.body["items"], tree.body["items"], "{scope}");
                assert_eq!(both.body["offers"], offers.body, "{scope}");
                continue;
            }
            refused += 1;
            let first = if tree.status == StatusCode::OK {
                &offers
            } else {
                &tree
            };
            assert_eq!(both.status, first.status, "{scope}: {}", both.body);
            assert_eq!(
                both.body["error"]["code"], first.body["error"]["code"],
                "{scope}: {}",
                both.body
            );
            assert!(both.body.get("items").is_none(), "{}", both.body);
            assert!(both.body.get("offers").is_none(), "{}", both.body);
        }
    }
    assert!(
        served > 0 && refused > 0,
        "{served} served, {refused} refused"
    );
    // The case the review named: an admin key on a person's root.
    let admin_on_root = get(
        &rig.router,
        "/v2/workspaces/alice/tree?counts=true&offers=true",
        &rig.admin,
        false,
    )
    .await;
    assert_eq!(
        admin_on_root.status,
        StatusCode::OK,
        "{}",
        admin_on_root.body
    );
}

// ---------------------------------------------------------------------------
// The Review pages' reads (bulk D, the review lane)
// ---------------------------------------------------------------------------

/// The reads the person's Review page and its one-item page add (design
/// notes rows 1, 4, 6, 15), each a read the API already serves, so each
/// costs the gate's one store call and the verb's own: the held listing as
/// `<user>-review` at the API's largest page (the list and "Waiting for
/// review" from one read), the person's key list as `<user>-web` (whether
/// an item's author is one of the person's keys), and the replaced
/// version as `<user>-review` (the change at page density). Printed, so
/// the counts the report states are the ones measured.
#[tokio::test]
async fn the_review_pages_reads_cost_the_gate_and_their_own_verbs_store_calls() {
    let rig = rig().await;
    let held = get(
        &rig.router,
        "/v2/review/held?limit=200",
        &web(&rig.alice, "review"),
        true,
    )
    .await;
    assert_eq!(held.status, StatusCode::OK, "{}", held.body);
    let keys = get(
        &rig.router,
        "/v2/keys?limit=200",
        &web(&rig.alice, "web"),
        true,
    )
    .await;
    assert_eq!(keys.status, StatusCode::OK, "{}", keys.body);
    let named = get(
        &rig.router,
        "/v2/review/held?ids=00000000-0000-4000-8000-000000000001",
        &web(&rig.alice, "review"),
        true,
    )
    .await;
    assert_eq!(named.status, StatusCode::OK, "{}", named.body);
    println!(
        "store calls: held listing {}, key list {}, named held {}",
        held.store_calls(),
        keys.store_calls(),
        named.store_calls()
    );
    // Measured 2026-11-13 over the in-memory store: the gate's one call
    // and the listing's three; the key list's eleven, as the Keys page
    // pays them; the named read's three. Since v0.9.2 the key list reads the
    // keys passed to the person from a disabled one, linked to them or
    // issued under them, two calls more (ADR-0097, amendment of 2026-12-05,
    // S9; measured 2026-12-06).
    assert_eq!(held.store_calls(), 4, "{}", held.line);
    assert_eq!(keys.store_calls(), 14, "{}", keys.line);
    assert_eq!(named.store_calls(), 4, "{}", named.line);
    // The held listing at 200 a page costs what it costs at 50: the page
    // size changes no store call.
    let fifty = get(
        &rig.router,
        "/v2/review/held?limit=50",
        &web(&rig.alice, "review"),
        true,
    )
    .await;
    assert_eq!(held.store_calls(), fifty.store_calls(), "{}", held.line);
    assert_eq!(
        keys.store_calls(),
        get(&rig.router, "/v2/keys", &web(&rig.alice, "web"), true)
            .await
            .store_calls()
    );
}

/// `n` workspaces, alice's root and `n - 1` beneath it, each holding one
/// row a user agent key wrote and nobody has judged, as the web bench
/// seeds them (`bench/web/run.py`).
async fn held_in_workspaces(rig: &Rig, n: usize) {
    let root = Reference::Name(Name::parse("alice").expect("a name"));
    let mut nodes = vec![root.clone()];
    for i in 1..n {
        let created = rig
            .app
            .create_workspace(
                rig.admin.as_str(),
                &Name::parse(&format!("p{i}")).expect("a name"),
                Some(root.clone()),
                None,
            )
            .await
            .expect("the workspace is created");
        nodes.push(Reference::Id(created.workspace.workspace_id));
    }
    let writer = rig
        .app
        .issue_key(
            rig.admin.as_str(),
            &IssueKeyRequest {
                profile: None,
                role: Role::Submitter,
                name: Name::parse("alice-bench-writer").expect("a name"),
                principal: "bench/writer".to_owned(),
                used_by: Some(UsedBy::Agent),
                default_workspace: Some(root.clone()),
                crew: None,
                grants: vec![GrantRequest {
                    node: root.clone(),
                    role: Role::Submitter,
                    deny: Vec::new(),
                    covers: Covers::Subtree,
                    create: false,
                }],
                connect_code: false,
                user: Some(Name::parse("alice").expect("a name")),
                guardrail_scope: None,
                expiry: None,
                requests_per_minute: None,
                person: None,
                create_workspaces: Vec::new(),
                binding: None,
            },
        )
        .await
        .expect("the writer key")
        .value;
    for (i, node) in nodes.into_iter().enumerate() {
        rig.app
            .submit_memory(
                writer.as_str(),
                &SubmitRequest {
                    on_similar: Default::default(),
                    anchor: None,
                    origin: None,
                    idempotency_key: format!("held-{i}"),
                    claim_key: None,
                    verb: None,
                    kind: MemoryKind::Memory,
                    body: format!("The service in area {i} logs one line per request."),
                    workspace: Some(node),
                    derives_from: Vec::new(),
                    severity: None,
                    rule: None,
                    kind_fields: None,
                    valid_from: None,
                    valid_until: None,
                    format: None,
                    title: None,
                },
            )
            .await
            .expect("the row is held");
    }
}

/// The held listing's store calls do not grow with the workspace count:
/// one held row in each of 6 workspaces and in each of 48 is served in the
/// same calls, since each row's workspace path comes from the walk that
/// found the reviewer's reviewer nodes, not from a read per workspace. The
/// web bench measured 13 and 55 before (ADR-0070 d8, 2026-11-13). Since
/// #448 each row's author person is read off the row, not resolved from its
/// author key, so the listing makes 5 calls where it made 7. Every row is
/// listed and held.
#[tokio::test]
async fn the_held_listings_store_calls_do_not_grow_with_the_workspaces() {
    let mut calls = Vec::new();
    for n in [6, 48] {
        let rig = rig().await;
        held_in_workspaces(&rig, n).await;
        let held = get(
            &rig.router,
            "/v2/review/held?limit=200",
            &web(&rig.alice, "review"),
            true,
        )
        .await;
        assert_eq!(held.status, StatusCode::OK, "{}", held.body);
        let items = held.body["items"].as_array().expect("items");
        assert_eq!(items.len(), n, "{}", held.body);
        for item in items {
            assert_eq!(item["state"], "held", "{item}");
        }
        // Each row's path is its workspace's, as the ancestry read derives it.
        let mut paths: Vec<&str> = items
            .iter()
            .map(|i| i["workspace_path"].as_str().expect("a path"))
            .collect();
        paths.sort_unstable();
        let mut expected: Vec<String> = std::iter::once("universe.alice".to_owned())
            .chain((1..n).map(|i| format!("universe.alice.p{i}")))
            .collect();
        expected.sort_unstable();
        assert_eq!(paths, expected);
        println!(
            "store calls: held listing at {n} workspaces {}",
            held.store_calls()
        );
        calls.push(held.store_calls());
    }
    // Six: the sixth is the one read of the rows' author key, cached for the
    // listing, which says whether a row in alice's root that a key an admin
    // issued there wrote is marked `same_user`: that key counts as the
    // admin's person, so its recorded author's person is not alice's (the
    // operator's decision of 2026-11-20, ADR-0089). The seventh reads the
    // page's `import_provenance` in one statement (ADR-0083 d11; #469).
    assert_eq!(calls, [7, 7], "the held listing's store calls at 6 and 48");
}

// ---------------------------------------------------------------------------
// The workspace picker's reads (design notes row 14, decided 2026-11-13)
// ---------------------------------------------------------------------------

/// The picker's hints are names only, from the uncounted tree read, which
/// every page that draws the field makes once; the counted read is made
/// only for an opened Browse. Each read's store calls over the rig's
/// tenant (`universe`, alice's root and bob's), for the two session keys
/// the pages read with: as `alice-web`, which reads `universe` and her root,
/// the uncounted read is 8 calls and the counted one 28; as `alice-admin`,
/// which reads the structure, 4 and 7. A page whose Browse is closed pays
/// the uncounted read alone, and the Atlas of `universe` takes its names
/// from its own counted read and pays neither.
#[tokio::test]
async fn the_pickers_hint_read_costs_less_than_browses_counted_read() {
    let rig = rig().await;
    for (capacity, nodes, names_calls, counted_calls) in [("web", 2, 8, 28), ("admin", 3, 4, 7)] {
        let bearer = web(&rig.alice, capacity);
        let names = get(
            &rig.router,
            "/v2/workspaces/universe/tree?limit=200",
            &bearer,
            true,
        )
        .await;
        let counted = get(
            &rig.router,
            "/v2/workspaces/universe/tree?counts=true",
            &bearer,
            true,
        )
        .await;
        assert_eq!(names.status, StatusCode::OK, "{}", names.body);
        assert_eq!(counted.status, StatusCode::OK, "{}", counted.body);
        assert_eq!(names.body["items"].as_array().map(Vec::len), Some(nodes));
        assert_eq!(
            names.store_calls(),
            names_calls,
            "{capacity}: {}",
            names.line
        );
        assert_eq!(
            counted.store_calls(),
            counted_calls,
            "{capacity}: {}",
            counted.line
        );
    }
}

// ---------------------------------------------------------------------------
// The redesign's fix round (bulk D): the top label read
// ---------------------------------------------------------------------------

/// A page that names a workspace under a top label it does not know reads
/// that label's node once, `GET /v2/workspaces/{top}/tree?limit=1`, whose
/// `user_root` mark says whether the names beneath it are `<user>.<name>`
/// (design notes row 20). Its store calls, as the admin key reading a
/// person's root and as a person's reviewer key reading its own, printed
/// so the counts ADR-0070's as-built rows state are the ones measured.
#[tokio::test]
async fn the_top_label_read_costs_the_gate_and_one_tree_walk() {
    let rig = rig().await;
    let admin = get(
        &rig.router,
        "/v2/workspaces/bob/tree?limit=1",
        &web(&rig.alice, "admin"),
        true,
    )
    .await;
    let review = get(
        &rig.router,
        "/v2/workspaces/alice/tree?limit=1",
        &web(&rig.alice, "review"),
        true,
    )
    .await;
    assert_eq!(admin.status, StatusCode::OK, "{}", admin.body);
    assert_eq!(review.status, StatusCode::OK, "{}", review.body);
    assert_eq!(admin.body["items"][0]["user_root"], true, "{}", admin.body);
    assert_eq!(
        review.body["items"][0]["user_root"], true,
        "{}",
        review.body
    );
    println!(
        "store calls: top label read as admin {}, as review {}",
        admin.store_calls(),
        review.store_calls()
    );
    // Measured 2026-11-13 over the in-memory store: the admin key reads
    // the structure, the reviewer key its access as well.
    assert_eq!(admin.store_calls(), 4, "{}", admin.line);
    assert_eq!(review.store_calls(), 7, "{}", review.line);
}

// ---------------------------------------------------------------------------
// The To do badge's counts read (ADR-0083 d6, d11)
// ---------------------------------------------------------------------------

/// The two reads the "To do · N" badge is drawn from, `GET /v2/todo/counts`
/// as `<user>-web` on the Personal side and `GET /v2/admin/todo/counts` as
/// `<user>-admin` on the admin side, cost the same store calls at 6 and 48
/// workspaces, and the admin read two (that each console page makes one of
/// them is `oml-web`'s `partial_answers.rs`, which calls every page). The
/// Personal read counts what the held listing serves `<user>-review`
/// through the listing's own store read: the gate's call, the reviewer
/// key's resolution and access, its reviewer walk and one page of held
/// rows, and the author's person for the `same_user` fence, so its store
/// calls do not grow with the workspaces, as the listing's do not. The
/// admin read is the gate's call and the key's resolution alone: no group
/// of it is built (d14).
#[tokio::test]
async fn the_todo_counts_reads_cost_the_same_store_calls_at_6_and_48_workspaces() {
    let mut calls = Vec::new();
    for n in [6, 48] {
        let rig = rig().await;
        held_in_workspaces(&rig, n).await;
        let counts = get(
            &rig.router,
            "/v2/todo/counts",
            &web(&rig.alice, "web"),
            true,
        )
        .await;
        assert_eq!(counts.status, StatusCode::OK, "{}", counts.body);
        let held = get(
            &rig.router,
            "/v2/review/held?limit=200",
            &web(&rig.alice, "review"),
            true,
        )
        .await;
        let listed = held.body["items"].as_array().expect("items").len();
        assert_eq!(counts.body["review"], listed, "{}", counts.body);
        assert_eq!(counts.body["truncated"], false);
        println!(
            "store calls: the counts read at {n} workspaces {}",
            counts.store_calls()
        );
        calls.push(counts.store_calls());
        let admin = get(
            &rig.router,
            "/v2/admin/todo/counts",
            &web(&rig.alice, "admin"),
            true,
        )
        .await;
        assert_eq!(admin.status, StatusCode::OK, "{}", admin.body);
        assert_eq!(
            admin.body,
            serde_json::json!({"alerts": 0, "acts_to_confirm": 0, "truncated": false})
        );
        // Measured 2026-11-19 over the in-memory store: the gate's call and
        // the use case's own resolution of the admin key, which reads its
        // access afresh as every later resolution in a request does
        // (ADR-0070 d8, #297); and since v0.8.5 the fixes read the alerts
        // are counted from (ADR-0096 d7), one call whatever their number.
        // Measured 2026-11-27: since v0.8.6 "Admin acts to confirm" adds
        // two reads, whatever the number of workspaces (ADR-0097 d2, d11).
        assert_eq!(
            admin.store_calls(),
            5,
            "the gate's call, the key's resolution, the fixes read and the two admin act reads: {}",
            admin.line
        );
    }
    assert_eq!(
        calls[0], calls[1],
        "the counts read's store calls at 6 and 48"
    );
}

/// The workspace page's reads, each a call the builder added (ADR-0082
/// d1, d6; Consequences), measured 2026-11-19 over the in-memory store:
/// the node with its approved counts by kind (10 store calls), the kind's
/// listing on the node (14) and an edit's read of the served tip whose text
/// the change is drawn against (4), none growing with the workspaces under
/// the person's root; and the person's own rows (`mine`), which the page
/// reads to offer Withdraw, at 6 calls and one more per row it lists, the
/// listing's own cost, not the page's (6 rows: 12; 48 rows: 54).
#[tokio::test]
async fn the_workspace_pages_reads_cost_the_same_at_6_and_48_workspaces() {
    let mut seen = Vec::new();
    for n in [6, 48] {
        let rig = rig().await;
        held_in_workspaces(&rig, n).await;
        let web_key = web(&rig.alice, "web");
        let node = get(&rig.router, "/v2/workspaces/alice", &web_key, true).await;
        assert_eq!(node.status, StatusCode::OK, "{}", node.body);
        assert!(node.body["approved_by_kind"].is_object(), "{}", node.body);
        let id = node.body["id"].as_str().expect("an id").to_owned();
        let list = get(
            &rig.router,
            &format!(
                "/v1/memories?with_own=true&include_text=true&limit=200&workspace={id}&kinds=skill"
            ),
            &web_key,
            true,
        )
        .await;
        assert_eq!(list.status, StatusCode::OK, "{}", list.body);
        let mine = get(
            &rig.router,
            &format!(
                "/v1/memories?mine=true&include_text=true&limit=200&workspace={id}&kinds=memory"
            ),
            &web_key,
            true,
        )
        .await;
        assert_eq!(mine.status, StatusCode::OK, "{}", mine.body);
        let row = mine.body["items"][0]["artifact_id"]
            .as_str()
            .expect("a row")
            .to_owned();
        let tip = get(&rig.router, &format!("/v1/memories/{row}"), &web_key, true).await;
        assert_eq!(tip.status, StatusCode::OK, "{}", tip.body);
        println!(
            "store calls at {n} workspaces: node {}, list {}, mine {}, tip {}",
            node.store_calls(),
            list.store_calls(),
            mine.store_calls(),
            tip.store_calls()
        );
        seen.push((
            node.store_calls(),
            list.store_calls(),
            mine.store_calls(),
            tip.store_calls(),
        ));
    }
    // The node read gained one store call on 2026-11-30: the gate list in
    // the review policy object (ADR-0086 d6; #420).
    assert_eq!(seen[0], (11, 14, 12, 4), "the reads at 6 workspaces");
    assert_eq!(seen[1], (11, 14, 54, 4), "the reads at 48 workspaces");
}

// ---------------------------------------------------------------------------
// The Catalog page's one read (ADR-0092 d7)
// ---------------------------------------------------------------------------

/// The Catalog page makes one catalog read a page as `<user>-web`,
/// `GET /v1/memories` without `own` and without text: the first page
/// carries each kind's counts, which cost the count statement beside the
/// listing's, and a page after it, read by its cursor, carries none and
/// costs the listing alone (ADR-0092 d6, d7; ADR-0083 d6's rule that each
/// page's reads are recorded here). Over alice's root holding two approved
/// memories, read one a page so the second page has a cursor. Printed, so
/// the counts the report states are the ones measured.
#[tokio::test]
async fn the_catalog_pages_read_costs_the_gate_the_listing_and_on_the_first_page_the_counts() {
    let rig = rig().await;
    let root = Reference::Name(Name::parse("alice").expect("a name"));
    let writer = rig
        .app
        .issue_key(
            rig.admin.as_str(),
            &IssueKeyRequest {
                profile: None,
                role: Role::Submitter,
                name: Name::parse("alice-catalog-writer").expect("a name"),
                principal: "catalog/writer".to_owned(),
                used_by: Some(UsedBy::Agent),
                default_workspace: Some(root.clone()),
                crew: None,
                grants: vec![GrantRequest {
                    node: root.clone(),
                    role: Role::Submitter,
                    deny: Vec::new(),
                    covers: Covers::Subtree,
                    create: false,
                }],
                connect_code: false,
                user: Some(Name::parse("alice").expect("a name")),
                guardrail_scope: None,
                expiry: None,
                requests_per_minute: None,
                person: None,
                create_workspaces: Vec::new(),
                binding: None,
            },
        )
        .await
        .expect("the writer key")
        .value;
    let reviewer = rig
        .app
        .issue_key(
            rig.admin.as_str(),
            &IssueKeyRequest {
                profile: None,
                role: Role::Reviewer,
                name: Name::parse("catalog-reviewer").expect("a name"),
                principal: "catalog/reviewer".to_owned(),
                used_by: Some(UsedBy::Agent),
                default_workspace: None,
                crew: None,
                grants: [Role::Reviewer, Role::Reader]
                    .into_iter()
                    .map(|role| GrantRequest {
                        node: root.clone(),
                        role,
                        deny: Vec::new(),
                        covers: Covers::Subtree,
                        create: false,
                    })
                    .collect(),
                connect_code: false,
                user: None,
                guardrail_scope: None,
                expiry: None,
                requests_per_minute: None,
                person: None,
                create_workspaces: Vec::new(),
                binding: None,
            },
        )
        .await
        .expect("the reviewer key")
        .value;
    for i in 0..2 {
        let id = rig
            .app
            .submit_memory(
                writer.as_str(),
                &SubmitRequest {
                    on_similar: Default::default(),
                    anchor: None,
                    origin: None,
                    idempotency_key: format!("catalog-{i}"),
                    claim_key: None,
                    verb: None,
                    kind: MemoryKind::Memory,
                    body: format!("The catalog row {i} is one claim tip."),
                    workspace: Some(root.clone()),
                    derives_from: Vec::new(),
                    severity: None,
                    rule: None,
                    kind_fields: None,
                    valid_from: None,
                    valid_until: None,
                    format: None,
                    title: None,
                },
            )
            .await
            .expect("the row is held")
            .receipt
            .memory_id;
        rig.app
            .post_verdict(
                reviewer.as_str(),
                id,
                oml_app::types::Verdict::Approve,
                None,
            )
            .await
            .expect("the reviewer approves");
    }
    let bearer = web(&rig.alice, "web");
    let first = get(
        &rig.router,
        "/v1/memories?workspace=alice&limit=1",
        &bearer,
        true,
    )
    .await;
    assert_eq!(first.status, StatusCode::OK, "{}", first.body);
    assert_eq!(first.body["counts"]["memory"], 2, "{}", first.body);
    let cursor = first.body["next_cursor"]
        .as_str()
        .expect("a second page")
        .to_owned();
    let after = get(
        &rig.router,
        &format!("/v1/memories?workspace=alice&limit=1&cursor={cursor}"),
        &bearer,
        true,
    )
    .await;
    assert_eq!(after.status, StatusCode::OK, "{}", after.body);
    assert!(after.body.get("counts").is_none(), "{}", after.body);
    assert_eq!(after.body["items"].as_array().map(Vec::len), Some(1));
    println!(
        "store calls: catalog first page {}, a page after it {}",
        first.store_calls(),
        after.store_calls()
    );
    // Measured 2026-11-18 over the in-memory store: the gate's and the
    // listing's calls on both pages, and on the first one call more, the
    // counts' statement. The design's estimate was two and one (ADR-0092
    // d7); the gate's resolution and the scoped listing's walk are what the
    // other listings here pay too.
    assert_eq!(first.store_calls(), 11, "{}", first.line);
    assert_eq!(after.store_calls(), 10, "{}", after.line);
}

/// The v0.8.5 console round's reads (ADR-0096 Consequences, "Budget"),
/// each a primary call of a new or changed page, measured over the
/// in-memory store and printed so the counts the report states are the
/// ones measured: the key builder's tree page as `<user>-web` (its form
/// and review `GET`s make `whoami` and this, two rounds); the admin
/// one-key page's `GET /v2/keys/{key}` as `<user>-admin`, which runs three
/// use cases (d4); the import list and one import as `<user>-web` (d6);
/// the To do brief group's `GET /v2/review/briefs` as `<user>-review`
/// (d7); and `whoami` with the person block, whose profile, month and
/// recalls ride on reads it already made (d9). The counts read's store
/// calls grow by the one brief read whatever the workspaces' number, which
/// `the_todo_counts_reads_cost_the_same_store_calls_at_6_and_48_workspaces`
/// holds.
#[tokio::test]
async fn the_v085_console_pages_reads_cost_their_measured_store_calls() {
    let rig = rig().await;
    let tree = get(
        &rig.router,
        "/v2/workspaces/alice/tree?limit=200",
        &web(&rig.alice, "web"),
        true,
    )
    .await;
    assert_eq!(tree.status, StatusCode::OK, "{}", tree.body);
    let one_key = get(
        &rig.router,
        "/v2/keys/bob-web",
        &web(&rig.alice, "admin"),
        true,
    )
    .await;
    assert_eq!(one_key.status, StatusCode::OK, "{}", one_key.body);
    let imports = get(&rig.router, "/v2/imports", &web(&rig.alice, "web"), true).await;
    assert_eq!(imports.status, StatusCode::OK, "{}", imports.body);
    let import = get(
        &rig.router,
        "/v2/imports/00000000-0000-4000-8000-000000000001",
        &web(&rig.alice, "web"),
        true,
    )
    .await;
    assert_eq!(import.status, StatusCode::NOT_FOUND, "{}", import.body);
    let briefs = get(
        &rig.router,
        "/v2/review/briefs",
        &web(&rig.alice, "review"),
        true,
    )
    .await;
    assert_eq!(briefs.status, StatusCode::OK, "{}", briefs.body);
    let person = get(&rig.router, "/v2/whoami", &web(&rig.alice, "web"), true).await;
    assert_eq!(person.status, StatusCode::OK, "{}", person.body);
    assert!(
        person.body["person"]["period"].is_string(),
        "{}",
        person.body
    );
    // Measured 2026-11-25: the tree page 8, as ADR-0096 d1 budgets it; the
    // one-key read 12, its three use cases' resolutions and reads (d4); the
    // import list 3 and one import 2 (d6); the brief group 5, the gate's
    // call, the key's resolution, its reviewer nodes and the one pending
    // read (d7); whoami with the person block 6, as before the round (d9).
    println!(
        "store calls: builder tree {}, one key {}, imports {}, one import {}, briefs {}, whoami with person {}",
        tree.store_calls(),
        one_key.store_calls(),
        imports.store_calls(),
        import.store_calls(),
        briefs.store_calls(),
        person.store_calls()
    );
    assert_eq!(tree.store_calls(), 8, "{}", tree.line);
    assert_eq!(one_key.store_calls(), 12, "{}", one_key.line);
    assert_eq!(imports.store_calls(), 3, "{}", imports.line);
    assert_eq!(import.store_calls(), 2, "{}", import.line);
    assert_eq!(briefs.store_calls(), 5, "{}", briefs.line);
    assert_eq!(person.store_calls(), 6, "{}", person.line);
}

/// The reads the v0.8.5 frames the integration finished add (ADR-0096,
/// `WorkspaceManage` P7, P9; `TodoScreen` P14; `AdminTodo`), each recorded
/// as measured (ADR-0083 d6's rule): the Brief kind's proposals, `GET
/// /v2/edges?kind=brief` as `<user>-web`; the status section's `GET
/// /v2/workspaces/{w}/offers` as `<user>-review`, made only outside the
/// person's root; To do's fixes group and the fix page's `GET
/// /v2/review/fixes` as `<user>-review`; and the admin To do's `GET
/// /v2/admin/investigations` as `<user>-admin`. The brief's members ride
/// on the node read, which keeps its count (ADR-0095's amendment of
/// 2026-11-24: `proposed_at` and `proposed_by` come from the rows it
/// returns). Printed, so the counts the report states are the ones
/// measured.
#[tokio::test]
async fn the_v085_finished_frames_reads_cost_their_measured_store_calls() {
    let rig = rig().await;
    let node = get(
        &rig.router,
        "/v2/workspaces/alice",
        &web(&rig.alice, "web"),
        true,
    )
    .await;
    assert_eq!(node.status, StatusCode::OK, "{}", node.body);
    assert!(node.body["brief"]["items"].is_array(), "{}", node.body);
    let id = node.body["id"].as_str().expect("an id").to_owned();
    let brief = get(
        &rig.router,
        &format!("/v2/edges?kind=brief&limit=200&workspace_id={id}"),
        &web(&rig.alice, "web"),
        true,
    )
    .await;
    assert_eq!(brief.status, StatusCode::OK, "{}", brief.body);
    let offers = get(
        &rig.router,
        "/v2/workspaces/alice/offers",
        &web(&rig.alice, "review"),
        true,
    )
    .await;
    assert_eq!(offers.status, StatusCode::OK, "{}", offers.body);
    let fixes = get(
        &rig.router,
        "/v2/review/fixes",
        &web(&rig.alice, "review"),
        true,
    )
    .await;
    assert_eq!(fixes.status, StatusCode::OK, "{}", fixes.body);
    let investigations = get(
        &rig.router,
        "/v2/admin/investigations",
        &web(&rig.alice, "admin"),
        true,
    )
    .await;
    assert_eq!(
        investigations.status,
        StatusCode::OK,
        "{}",
        investigations.body
    );
    println!(
        "store calls: node {}, brief edges {}, offers {}, review fixes {}, investigations {}",
        node.store_calls(),
        brief.store_calls(),
        offers.store_calls(),
        fixes.store_calls(),
        investigations.store_calls()
    );
    // Measured 2026-11-25: the node 10, as before the round; the brief's
    // edges 4; the offers 37, the operation's own cost, which the status
    // section spends only on a shared workspace's page; the review fixes
    // 2; the investigations 2. On 2026-11-30 the node and the offers each
    // gained one, the gate list read for the review policy object
    // (ADR-0086 d6; #420).
    assert_eq!(node.store_calls(), 11, "{}", node.line);
    assert_eq!(brief.store_calls(), 4, "{}", brief.line);
    assert_eq!(offers.store_calls(), 38, "{}", offers.line);
    assert_eq!(fixes.store_calls(), 2, "{}", fixes.line);
    assert_eq!(investigations.store_calls(), 2, "{}", investigations.line);
}

/// The People page's read, `GET /v2/web/emails` as `<user>-admin`, one page
/// of the allowlist, costs what it cost before the Grant read form joined
/// the page: the form adds no read (ADR-0096, the operator's decision of
/// 2026-11-25).
#[tokio::test]
async fn the_people_pages_read_costs_its_measured_store_calls() {
    let rig = rig().await;
    let people = get(
        &rig.router,
        "/v2/web/emails?limit=200",
        &web(&rig.alice, "admin"),
        true,
    )
    .await;
    assert_eq!(people.status, StatusCode::OK, "{}", people.body);
    println!("store calls: people {}", people.store_calls());
    // Measured 2026-11-25: the gate's call and the one allowlist page.
    assert_eq!(people.store_calls(), 2, "{}", people.line);
}

/// Rotate's one act, `POST /v2/keys/{key}/rotate`, measured as the Keys
/// tabs send it (ADR-0096 d13): the tab's list read is unchanged, since the
/// button rides the rows it already lists, and the act costs the claim of
/// its Idempotency-Key, the key read, the cut-off check and the commit.
/// Here the tenant's admin key rotates itself with a grace.
#[tokio::test]
async fn the_rotate_act_costs_its_measured_store_calls() {
    let rig = rig().await;
    let rotated = send(
        &rig.router,
        Request::post("/v2/keys/root-admin/rotate").header("idempotency-key", "rotate-once"),
        r#"{"grace_seconds": 3600}"#,
        &rig.admin,
        false,
    )
    .await;
    assert_eq!(rotated.status, StatusCode::OK, "{}", rotated.body);
    assert!(rotated.body["value"].is_string(), "{}", rotated.body);
    println!("store calls: rotate {}", rotated.store_calls());
    // Measured 2026-11-25: 12, the caller's resolution, the claim and its
    // record, the name and key reads, the cut-off check, the head and the
    // commit.
    assert_eq!(rotated.store_calls(), 12, "{}", rotated.line);
}

/// The admin read of one memory serves the workspace's review policy, so
/// the admin one-memory page spends no third round on `GET
/// /v2/workspaces/{w}` (#362; ADR-0070 d8): the read grows by the policy's
/// gate-list read, which the item asks for, and the page loses a request
/// that cost more. Printed, so the count the report states is the one
/// measured.
#[tokio::test]
async fn the_admin_read_of_one_memory_serves_the_policy_in_its_measured_store_calls() {
    let rig = rig().await;
    held_in_workspaces(&rig, 1).await;
    let admin = web(&rig.alice, "admin");
    let opened = send(
        &rig.router,
        Request::post("/v2/admin/investigations"),
        r#"{"reason":"ticket 44: one memory's policy"}"#,
        &admin,
        true,
    )
    .await;
    assert_eq!(opened.status, StatusCode::CREATED, "{}", opened.body);
    let investigation = opened.body["investigation_id"]
        .as_str()
        .expect("an id")
        .to_owned();
    let search = send(
        &rig.router,
        Request::post("/v2/admin/memories/search"),
        &format!(r#"{{"investigation":"{investigation}","limit":1}}"#),
        &admin,
        true,
    )
    .await;
    assert_eq!(search.status, StatusCode::OK, "{}", search.body);
    let id = search.body["items"][0]["artifact_id"]
        .as_str()
        .expect("the held row")
        .to_owned();
    let read = get(
        &rig.router,
        &format!("/v2/admin/memories/{id}?investigation={investigation}"),
        &admin,
        true,
    )
    .await;
    assert_eq!(read.status, StatusCode::OK, "{}", read.body);
    assert_eq!(read.body["policy"]["k"], 1, "{}", read.body);
    // Measured 2026-12-03: 15, of which the policy is one, its gate-list
    // read (`App::gate_list`); the page's dropped workspace read cost more.
    println!(
        "store calls: admin read of one memory {}",
        read.store_calls()
    );
    assert_eq!(read.store_calls(), 15, "{}", read.line);
}

/// Two reads v0.9.1's console added, each recorded as measured (ADR-0083
/// d6's rule; review round 1 of #594, console-4 and console-5): the Keys
/// page's **Reads** form reads `GET /v2/workspaces/{w}/releases?
/// state=published` once per workspace the key is granted, deduplicated,
/// as the capacity that will act, so its calls are this count times the
/// key's granted workspaces (ADR-0085, note of 2026-12-04); and every
/// Personal To do reads `GET /v2/admin/acts?to_confirm=true` as
/// `<user>-web`, concurrently with its other reads, unconditionally,
/// since no count the page already reads says whether an act waits on the
/// person as a reviewer (ADR-0097, note of 2026-12-04). Printed, so the
/// counts the report states are the ones measured.
#[tokio::test]
async fn the_binding_forms_label_read_and_to_dos_reviewer_acts_read_cost_their_measured_store_calls()
 {
    let rig = rig().await;
    let releases = get(
        &rig.router,
        "/v2/workspaces/alice/releases?state=published",
        &web(&rig.alice, "web"),
        true,
    )
    .await;
    assert_eq!(releases.status, StatusCode::OK, "{}", releases.body);
    let to_confirm = get(
        &rig.router,
        "/v2/admin/acts?to_confirm=true",
        &web(&rig.bob, "web"),
        true,
    )
    .await;
    assert_eq!(to_confirm.status, StatusCode::OK, "{}", to_confirm.body);
    println!(
        "store calls: releases of one workspace {}, reviewer acts to confirm {}",
        releases.store_calls(),
        to_confirm.store_calls()
    );
    // Measured 2026-12-04: one workspace's published releases 5, the
    // gate's call, the node's resolution and access, and the listing; the
    // reviewer acts 2 with none pending, the gate's call and the pending
    // acts' read, plus the reviewer nodes' read per pending act that
    // reaches an in-progress workspace.
    assert_eq!(releases.store_calls(), 5, "{}", releases.line);
    assert_eq!(to_confirm.store_calls(), 2, "{}", to_confirm.line);
}
