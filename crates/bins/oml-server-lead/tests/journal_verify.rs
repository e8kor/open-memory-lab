//! The journal verification checkpoint and the journal key's pre-flight
//! (ADR-0002 d7i, d7j, decided by the operator on 2026-12-06; the note of
//! 2026-12-06 on ADR-0097 answer 13; #604), against a throwaway database:
//! which rows a start trusts, what a check verifies from them, what a break
//! deletes, and the three journal-key routes under the deployment token.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use axum::Router;
use axum::body::{Body, to_bytes};
use axum::http::{HeaderMap, Request, StatusCode};
use serde_json::{Value, json};
use sqlx::postgres::PgConnection;
use sqlx::{Connection, Executor};
use tower::ServiceExt as _;
use uuid::Uuid;

use oml_app::domain::{ChainHead, KeySet, Sha256Hash, cross_sign_rotation, key_fingerprint};
use oml_app::ed25519_dalek::SigningKey;
use oml_app::ports::{IdGen as _, JournalStore as _};
use oml_pg::PgStore;
use oml_server_lead::journal_verify::{
    ChainFailure, ChainVerifier, CheckpointStats, CheckpointUse, KeyChains, LeadJournalVerifier,
    names_map_digest,
};
use oml_server_lead::{LeadStart, OsIds, lead_state, pg_ping};
use oml_transport_http::journal_key::DeploymentToken;

// ---------------------------------------------------------------------------
// Throwaway database (the http_api.rs pattern)
// ---------------------------------------------------------------------------

fn base_url() -> String {
    std::env::var("DATABASE_URL")
        .expect("DATABASE_URL names a throwaway PostgreSQL cluster; no suite defaults to one, so none reaches a live server")
}

const PAIR_PASSWORD: &str = "oml_test_pair";

fn role_url(db: &str, role: &str) -> String {
    let base = base_url();
    let (scheme, rest) = base
        .split_once("://")
        .expect("DATABASE_URL is a postgres:// URL");
    let (_, host_path) = rest.rsplit_once('@').expect("DATABASE_URL names its user");
    let (host, _) = host_path
        .split_once('/')
        .expect("DATABASE_URL names a database path");
    format!("{scheme}://{role}:{PAIR_PASSWORD}@{host}/{db}")
}

fn owner_url(db: &str) -> String {
    role_url(db, &format!("{db}_owner"))
}

fn serving_url(db: &str) -> String {
    role_url(db, &format!("{db}_serving"))
}

static DB_N: AtomicU64 = AtomicU64::new(0);

/// A fresh database with its role pair, migrated, and its store over the
/// serving login; `None`, printed, where `DATABASE_URL`'s role cannot mint
/// roles (ADR-0034 d8).
async fn fresh_store() -> Option<(String, PgStore)> {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock after the epoch")
        .subsec_nanos();
    let db = format!(
        "oml_test_jv_{}_{}_{nanos:08x}",
        std::process::id(),
        DB_N.fetch_add(1, Ordering::SeqCst)
    );
    let mut admin = PgConnection::connect(&base_url())
        .await
        .expect("admin connect");
    let (role, mints): (String, bool) = sqlx::query_as(
        "SELECT current_user::text, rolsuper FROM pg_roles WHERE rolname = current_user",
    )
    .fetch_one(&mut admin)
    .await
    .expect("role attributes");
    if !mints {
        assert!(
            std::env::var("OML_TEST_REQUIRE_SPLIT").as_deref() != Ok("1"),
            "{role} cannot create roles, and OML_TEST_REQUIRE_SPLIT=1 requires the role pair"
        );
        println!("did not run: {role} cannot create roles");
        return None;
    }
    for r in ["owner", "serving"] {
        admin
            .execute(format!("CREATE ROLE {db}_{r} LOGIN PASSWORD '{PAIR_PASSWORD}'").as_str())
            .await
            .expect("mint the role pair");
    }
    admin
        .execute(format!("CREATE DATABASE {db} OWNER {db}_owner").as_str())
        .await
        .expect("create throwaway database");
    let store = PgStore::connect(&serving_url(&db))
        .await
        .expect("connect")
        .with_owner_url(&owner_url(&db));
    store
        .migrate(&owner_url(&db))
        .await
        .expect("embedded migrations apply");
    Some((db, store))
}

async fn drop_db(name: &str) {
    if let Ok(mut admin) = PgConnection::connect(&base_url()).await {
        let _ = admin
            .execute(format!("DROP DATABASE IF EXISTS {name} WITH (FORCE)").as_str())
            .await;
        for role in ["serving", "owner"] {
            let _ = admin
                .execute(format!("DROP ROLE IF EXISTS {name}_{role}").as_str())
                .await;
        }
    }
}

/// `sql` as the cluster's superuser in `db`, past the journal's
/// append-only guard: the tamper a test needs, as a role that passes
/// `journal_guard` could make it.
async fn tamper(db: &str, sql: &str, tenant: Uuid) -> u64 {
    let (head, _) = base_url()
        .rsplit_once('/')
        .map(|(h, p)| (h.to_owned(), p.to_owned()))
        .expect("DATABASE_URL names a database path");
    let mut superuser = PgConnection::connect(&format!("{head}/{db}"))
        .await
        .expect("the superuser connects");
    superuser
        .execute("SET session_replication_role = replica")
        .await
        .expect("past the append-only guard");
    let n = sqlx::query(sql)
        .bind(tenant)
        .execute(&mut superuser)
        .await
        .expect("tamper")
        .rows_affected();
    superuser.close().await.expect("close");
    n
}

/// Seq 2's signature replaced by seq 3's: the event no longer verifies.
const BREAK_SEQ_2: &str = "UPDATE journal SET sig = (SELECT sig FROM journal WHERE tenant_id = $1 AND seq = 3) \
     WHERE tenant_id = $1 AND seq = 2";

// ---------------------------------------------------------------------------
// Requests
// ---------------------------------------------------------------------------

async fn send(
    router: &Router,
    method: &str,
    path: &str,
    headers: &[(&str, &str)],
    body: Option<Value>,
) -> (StatusCode, HeaderMap, Value) {
    let mut builder = Request::builder().method(method).uri(path);
    for (name, value) in headers {
        builder = builder.header(*name, *value);
    }
    let body = match body {
        None => Body::empty(),
        Some(v) => {
            builder = builder.header("content-type", "application/json");
            Body::from(v.to_string())
        }
    };
    let response = router
        .clone()
        .oneshot(builder.body(body).expect("request builds"))
        .await
        .expect("infallible router");
    let status = response.status();
    let headers = response.headers().clone();
    let bytes = to_bytes(response.into_body(), 1 << 22)
        .await
        .expect("body collects");
    let value = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).expect("responses are JSON")
    };
    (status, headers, value)
}

fn code(body: &Value) -> &str {
    body["error"]["code"].as_str().unwrap_or("<no code>")
}

/// The lead's start with its operator tokens and deployment token under
/// `dir`, and `previous` as the two journal settings give it.
async fn start(
    store: &PgStore,
    key: &SigningKey,
    dir: Option<&std::path::Path>,
    previous: Option<oml_app::app::PreviousJournalKey>,
) -> LeadStart {
    oml_server_lead::start_lead_hosted(
        store,
        key.clone(),
        None,
        oml_fetch::PinnedFetcher,
        oml_transport_http::traffic::Traffic::default(),
        None,
        oml_app::domain::brief::BRIEF_MAX_TOKENS_DEFAULT,
        None,
        None,
        None,
        oml_transport_http::session::WebClient::default(),
        false,
        None,
        None,
        oml_server_lead::host::HostVerbs {
            token_dir: dir.map(std::path::Path::to_path_buf),
            mailer: None,
        },
        previous,
    )
    .await
    .expect("the start reads the store")
}

/// A tenant bootstrapped over `started`'s router, and `extra` workspaces
/// created under its root, so its chain holds more than the bootstrap's
/// events. Answers the admin key and the tenant.
async fn tenant_with_events(started: &LeadStart, extra: usize) -> (String, Uuid) {
    let token = started
        .enrollment_token
        .clone()
        .expect("an empty deployment mints an enrollment token");
    let (status, _, body) = send(
        &started.router,
        "POST",
        "/v2/bootstrap/claim",
        &[],
        Some(json!({
            "enrollment_token": token, "person": "founder", "email": "founder@example.com",
            "name": "root-admin", "tenant_name": "test-tenant",
            "admin_principal": "platform/admin",
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "bootstrap: {body}");
    let admin = body["value"].as_str().expect("the admin key").to_owned();
    let tenant = Uuid::parse_str(body["tenant_id"].as_str().expect("tenant")).expect("uuid");
    let root = body["root_workspace_id"].as_str().expect("root").to_owned();
    let bearer = format!("Bearer {admin}");
    for n in 0..extra {
        let idem = format!("wa-{n}");
        let (status, _, body) = send(
            &started.router,
            "POST",
            "/v2/workspaces",
            &[("authorization", &bearer), ("idempotency-key", &idem)],
            Some(json!({ "parent": root, "name": format!("area-{n}") })),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED, "workspace: {body}");
    }
    (admin, tenant)
}

/// A lead over a fresh database with one tenant whose chain `key` signed,
/// and the tenant and its head seq. The token directory is the caller's.
async fn seeded(key: &SigningKey, extra: usize) -> Option<(String, PgStore, Uuid)> {
    let (db, store) = fresh_store().await?;
    let first = start(&store, key, None, None).await;
    let (_, tenant) = tenant_with_events(&first, extra).await;
    Some((db, store, tenant))
}

async fn head(store: &PgStore, tenant: Uuid) -> ChainHead {
    store
        .chain_head(tenant)
        .await
        .expect("the head reads")
        .expect("a chain")
}

fn token_dir() -> std::path::PathBuf {
    std::env::temp_dir().join(format!("oml-journal-verify-{}", OsIds.new_id()))
}

fn deployment_token(dir: &std::path::Path) -> String {
    std::fs::read_to_string(dir.join("deployment.token"))
        .expect("the deployment token is written")
        .trim()
        .to_owned()
}

/// Polls a run until it is no longer running.
async fn finished_run(router: &Router, token: &str, run_id: &str) -> Value {
    for _ in 0..600 {
        let (status, _, run) = send(
            router,
            "GET",
            &format!("/v2/operator/journal-key/verify/{run_id}"),
            &[("oml-operator-token", token)],
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{run}");
        if run["state"] != "running" {
            return run;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    panic!("the run did not finish");
}

/// Starts a run with `body` and waits for it.
async fn run(router: &Router, token: &str, body: Value) -> Value {
    let (status, _, started) = send(
        router,
        "POST",
        "/v2/operator/journal-key/verify",
        &[("oml-operator-token", token)],
        Some(body),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{started}");
    let run_id = started["run_id"].as_str().expect("a run id").to_owned();
    finished_run(router, token, &run_id).await
}

/// A router over `store` under `key`, writes open or closed as `open` says,
/// with a deployment token and the lead's verifier, as the start composes
/// them.
fn routed(store: &PgStore, key: &SigningKey, open: bool, token: &str) -> Router {
    lead_state(
        store,
        key.clone(),
        pg_ping(store.pool().clone()),
        open,
        None,
    )
    .with_deployment_token(DeploymentToken::new(token))
    .with_journal_verifier(Arc::new(LeadJournalVerifier::new(
        store.clone(),
        key.clone(),
        None,
        KeyChains::default(),
        CheckpointStats::default(),
    )))
    .into_router()
}

fn rotation_body(old: &SigningKey, new: &SigningKey, previous: &SigningKey) -> Value {
    json!({
        "new_public_key": hex::encode(new.verifying_key().as_bytes()),
        "previous_public_key": hex::encode(previous.verifying_key().as_bytes()),
        "previous_key_cross_sig": hex::encode(cross_sign_rotation(old, &new.verifying_key()).to_bytes()),
    })
}

fn key() -> SigningKey {
    SigningKey::from_bytes(&OsIds.new_secret())
}

// ---------------------------------------------------------------------------
// The checkpoint at a start (d7j)
// ---------------------------------------------------------------------------

/// d7j: a start verifies a chain from its trusted checkpoint, so its time
/// follows the events written since: the second start verifies only what
/// the first start's own acts appended after its check.
#[tokio::test]
async fn a_start_verifies_only_the_events_after_a_trusted_checkpoint() {
    let signing = key();
    let Some((db, store, tenant)) = seeded(&signing, 2).await else {
        return;
    };
    let first = start(&store, &signing, None, None).await;
    first.fork_check.as_ref().expect("the chain verifies");
    let check = &first.journal_checks[0];
    assert_eq!(check.checkpoint, CheckpointUse::None, "no row before");
    assert_eq!(check.from_seq, 1);
    assert_eq!(check.events, check.head_seq, "the whole chain");
    let row = store
        .journal_checkpoint(tenant)
        .await
        .expect("a read")
        .expect("the start writes the row");
    assert_eq!(row.seq, check.head_seq);
    assert_eq!(row.signer_key_id, key_fingerprint(&signing.verifying_key()));
    let after_first = head(&store, tenant).await.seq;

    let second = start(&store, &signing, None, None).await;
    second.fork_check.as_ref().expect("the chain verifies");
    let check = &second.journal_checks[0];
    assert_eq!(check.checkpoint, CheckpointUse::Used);
    assert_eq!(check.from_seq, row.seq + 1);
    assert_eq!(check.events, after_first - row.seq, "only the events since");
    drop(second);
    drop(store);
    drop_db(&db).await;
}

/// d7j: a row whose signature verifies under no key the lead trusts is
/// ignored, named `signature_unknown`; the chain is verified from seq 1 and
/// the row rewritten under the lead's key.
#[tokio::test]
async fn a_checkpoint_signed_by_an_unknown_key_is_ignored_and_the_chain_is_verified_in_full() {
    let signing = key();
    let Some((db, store, tenant)) = seeded(&signing, 1).await else {
        return;
    };
    let stranger = key();
    let at = head(&store, tenant).await;
    let forged =
        ChainVerifier::new(&store, &stranger, None).checkpoint_row(&at, &names_map_digest());
    store
        .write_journal_checkpoint(&forged, true)
        .await
        .expect("the row is written");

    let started = start(&store, &signing, None, None).await;
    started.fork_check.as_ref().expect("the chain verifies");
    let check = &started.journal_checks[0];
    assert_eq!(
        check.checkpoint,
        CheckpointUse::Ignored("signature_unknown")
    );
    assert_eq!(check.from_seq, 1);
    assert_eq!(check.events, at.seq, "verified in full");
    let row = store
        .journal_checkpoint(tenant)
        .await
        .expect("a read")
        .expect("a row");
    assert_eq!(row.signer_key_id, key_fingerprint(&signing.verifying_key()));
    drop(started);
    drop(store);
    drop_db(&db).await;
}

/// d7j (605-2): a row the previous key signed is trusted only below the
/// rotation that names it as old; one at or past it is ignored
/// `retired_key`, and one below it is used.
#[tokio::test]
async fn a_checkpoint_signed_by_the_previous_key_past_its_rotation_is_ignored() {
    let old = key();
    let Some((db, store, tenant)) = seeded(&old, 1).await else {
        return;
    };
    let below = head(&store, tenant).await;
    let new = key();
    let previous = oml_app::app::PreviousJournalKey {
        public_key: old.verifying_key(),
        cross_sig: Some(cross_sign_rotation(&old, &new.verifying_key())),
    };
    let rotated = start(&store, &new, None, Some(previous)).await;
    rotated.fork_check.as_ref().expect("the rotation verifies");
    drop(rotated);
    let past = head(&store, tenant).await;
    assert!(past.seq > below.seq, "the rotation is journalled");

    let by_old = ChainVerifier::new(&store, &old, None);
    store
        .write_journal_checkpoint(&by_old.checkpoint_row(&past, &names_map_digest()), true)
        .await
        .expect("the row is written");
    let started = start(&store, &new, None, Some(previous)).await;
    started.fork_check.as_ref().expect("the chain verifies");
    assert_eq!(
        started.journal_checks[0].checkpoint,
        CheckpointUse::Ignored("retired_key")
    );
    drop(started);

    store
        .write_journal_checkpoint(&by_old.checkpoint_row(&below, &names_map_digest()), true)
        .await
        .expect("the row is written");
    let started = start(&store, &new, None, Some(previous)).await;
    started.fork_check.as_ref().expect("the chain verifies");
    let check = &started.journal_checks[0];
    assert_eq!(check.checkpoint, CheckpointUse::Used, "below its rotation");
    assert_eq!(check.from_seq, below.seq + 1);
    drop(started);
    drop(store);
    drop_db(&db).await;
}

/// d7j (605-2, as the fix of 2026-12-08 reads it): on a chain that holds
/// no rotation naming the previous key as old, as on every tenant created
/// after the rotation, a row that key signed is ignored `retired_key`, and
/// the chain is verified from seq 1.
#[tokio::test]
async fn a_previous_key_checkpoint_on_a_chain_created_after_the_rotation_is_ignored() {
    let old = key();
    let new = key();
    // The tenant is created under the new key: its chain names no rotation.
    let Some((db, store, tenant)) = seeded(&new, 1).await else {
        return;
    };
    let at = head(&store, tenant).await;
    let previous = oml_app::app::PreviousJournalKey {
        public_key: old.verifying_key(),
        cross_sig: Some(cross_sign_rotation(&old, &new.verifying_key())),
    };
    let forged = ChainVerifier::new(&store, &old, None).checkpoint_row(&at, &names_map_digest());
    store
        .write_journal_checkpoint(&forged, true)
        .await
        .expect("the row is written");
    let started = start(&store, &new, None, Some(previous)).await;
    started.fork_check.as_ref().expect("the chain verifies");
    let check = &started.journal_checks[0];
    assert_eq!(check.checkpoint, CheckpointUse::Ignored("retired_key"));
    assert_eq!(check.from_seq, 1, "verified in full: {check:?}");
    drop(started);
    drop(store);
    drop_db(&db).await;
}

/// d7j (605-2, as the fix of 2026-12-08 reads it): the rotations are read
/// by their `event_type` column, so a chain whose rotation row's column was
/// edited reads as holding none; a row the previous key signed past that
/// rotation is then ignored `retired_key` and the chain is verified from
/// seq 1, never trusted for want of the rotation.
#[tokio::test]
async fn a_previous_key_checkpoint_past_a_rotation_whose_event_type_was_edited_is_ignored() {
    let old = key();
    let Some((db, store, tenant)) = seeded(&old, 1).await else {
        return;
    };
    let new = key();
    let previous = oml_app::app::PreviousJournalKey {
        public_key: old.verifying_key(),
        cross_sig: Some(cross_sign_rotation(&old, &new.verifying_key())),
    };
    let rotated = start(&store, &new, None, Some(previous)).await;
    rotated.fork_check.as_ref().expect("the rotation verifies");
    drop(rotated);
    let past = head(&store, tenant).await;
    let by_old = ChainVerifier::new(&store, &old, None);
    store
        .write_journal_checkpoint(&by_old.checkpoint_row(&past, &names_map_digest()), true)
        .await
        .expect("the row is written");
    assert_eq!(
        tamper(
            &db,
            "UPDATE journal SET event_type = 'system.other' \
             WHERE tenant_id = $1 AND event_type = 'system.signing_key_rotated'",
            tenant,
        )
        .await,
        1
    );
    let started = start(&store, &new, None, Some(previous)).await;
    let check = &started.journal_checks[0];
    assert_eq!(check.checkpoint, CheckpointUse::Ignored("retired_key"));
    assert_eq!(check.from_seq, 1, "verified in full: {check:?}");
    drop(started);
    drop(store);
    drop_db(&db).await;
}

/// d7j B5, as the note of 2026-12-08 (J4) amends it: a start refused
/// `journal_key_changed` writes no checkpoint, though d7g's check verified
/// a tenant before another failed; and it deletes the row at or above the
/// break it found, which the next start would otherwise trust.
#[tokio::test]
async fn a_start_refused_journal_key_changed_writes_no_checkpoint_and_deletes_the_row_above_its_break()
 {
    let old = key();
    let Some((db, store, one)) = seeded(&old, 1).await else {
        return;
    };
    let other = oml_server_lead::lead_app(&store, old.clone())
        .bootstrap_tenant(&oml_app::types::BootstrapRequest {
            tenant_name: oml_app::domain::name::Name::parse("second-tenant").expect("a name"),
            admin_key_name: oml_app::domain::name::Name::parse("root-admin").expect("a name"),
            admin_principal: "platform/second".to_owned(),
        })
        .await
        .expect("a second tenant")
        .tenant_id;
    let started = start(&store, &old, None, None).await;
    started.fork_check.as_ref().expect("both chains verify");
    drop(started);
    // One tenant verifies, the other is broken below its row.
    let (good, broken) = (one, other);
    assert_eq!(
        tamper(
            &db,
            "DELETE FROM journal_verified WHERE tenant_id = $1",
            good
        )
        .await,
        1
    );
    assert!(
        store
            .journal_checkpoint(broken)
            .await
            .expect("a read")
            .is_some()
    );
    assert_eq!(tamper(&db, BREAK_SEQ_2, broken).await, 1);

    let new = key();
    let previous = oml_app::app::PreviousJournalKey {
        public_key: old.verifying_key(),
        cross_sig: Some(cross_sign_rotation(&old, &new.verifying_key())),
    };
    let refused = start(&store, &new, None, Some(previous)).await;
    let failure = refused
        .fork_check
        .as_ref()
        .expect_err("the start is refused");
    assert!(failure.contains("journal_key_changed"), "{failure}");
    drop(refused);
    assert_eq!(
        store.journal_checkpoint(good).await.expect("a read"),
        None,
        "the refused start writes no row"
    );
    assert_eq!(
        store.journal_checkpoint(broken).await.expect("a read"),
        None,
        "the row above the break is deleted"
    );
    drop(store);
    drop_db(&db).await;
}

/// d7j: a row whose `head_hash` is not the stored event's at its seq,
/// recomputed from its bytes, is ignored `hash_mismatch`; so is one past
/// the head, `beyond_head`.
#[tokio::test]
async fn a_checkpoint_whose_event_hash_differs_is_ignored() {
    let signing = key();
    let Some((db, store, tenant)) = seeded(&signing, 1).await else {
        return;
    };
    let at = head(&store, tenant).await;
    let verifier = ChainVerifier::new(&store, &signing, None);
    let wrong = ChainHead {
        hash: Sha256Hash::digest(b"another event"),
        ..at
    };
    store
        .write_journal_checkpoint(&verifier.checkpoint_row(&wrong, &names_map_digest()), true)
        .await
        .expect("the row is written");
    let keys = KeySet::new(vec![signing.verifying_key()]);
    let check = verifier.check_tenant(tenant, &keys, false, None).await;
    assert_eq!(check.checkpoint, CheckpointUse::Ignored("hash_mismatch"));
    assert_eq!(check.events, at.seq);
    check.result.expect("the chain verifies");

    let beyond = ChainHead {
        seq: at.seq + 5,
        ..at
    };
    store
        .write_journal_checkpoint(&verifier.checkpoint_row(&beyond, &names_map_digest()), true)
        .await
        .expect("the row is written");
    let check = verifier.check_tenant(tenant, &keys, false, None).await;
    assert_eq!(check.checkpoint, CheckpointUse::Ignored("beyond_head"));
    check.result.expect("the chain verifies");
    let row = store
        .journal_checkpoint(tenant)
        .await
        .expect("a read")
        .expect("a row");
    assert_eq!(row.seq, at.seq, "an ignored row is replaced, even downward");
    drop(store);
    drop_db(&db).await;
}

/// d7j (605-12): a row naming another former-name map is still checked for
/// its signature and its event's hash; a trusted one spares the prefix its
/// signature checks and the prefix is read for names.
#[tokio::test]
async fn a_checkpoint_with_another_names_map_is_still_checked_for_signature_and_hash() {
    let signing = key();
    let Some((db, store, tenant)) = seeded(&signing, 1).await else {
        return;
    };
    let at = head(&store, tenant).await;
    let keys = KeySet::new(vec![signing.verifying_key()]);
    let verifier = ChainVerifier::new(&store, &signing, None);

    let stranger =
        ChainVerifier::new(&store, &key(), None).checkpoint_row(&at, "sha256:another-map");
    store
        .write_journal_checkpoint(&stranger, true)
        .await
        .expect("written");
    let check = verifier.check_tenant(tenant, &keys, false, None).await;
    assert_eq!(
        check.checkpoint,
        CheckpointUse::Ignored("signature_unknown")
    );
    assert_eq!(
        check.names_read, 0,
        "an ignored row reads nothing for names alone"
    );

    let wrong = ChainHead {
        hash: Sha256Hash::digest(b"another event"),
        ..at
    };
    store
        .write_journal_checkpoint(&verifier.checkpoint_row(&wrong, "sha256:another-map"), true)
        .await
        .expect("written");
    let check = verifier.check_tenant(tenant, &keys, false, None).await;
    assert_eq!(check.checkpoint, CheckpointUse::Ignored("hash_mismatch"));

    store
        .write_journal_checkpoint(&verifier.checkpoint_row(&at, "sha256:another-map"), true)
        .await
        .expect("written");
    let check = verifier.check_tenant(tenant, &keys, false, None).await;
    assert_eq!(check.checkpoint, CheckpointUse::Used);
    assert_eq!(check.names_read, at.seq, "the prefix is read for names");
    assert_eq!(check.events, 0, "and none of its signatures");
    drop(store);
    drop_db(&db).await;
}

/// d7j: under a row whose map is not the running map's, the prefix is read
/// for former names only: a prefix event whose signature no longer
/// verifies passes, and a former name in it is still found.
#[tokio::test]
async fn a_changed_former_name_map_reads_the_prefix_for_names_without_verifying_signatures() {
    let signing = key();
    let Some((db, store, tenant)) = seeded(&signing, 2).await else {
        return;
    };
    let at = head(&store, tenant).await;
    let verifier = ChainVerifier::new(&store, &signing, None);
    store
        .write_journal_checkpoint(&verifier.checkpoint_row(&at, "sha256:another-map"), true)
        .await
        .expect("written");
    assert_eq!(tamper(&db, BREAK_SEQ_2, tenant).await, 1);
    // A former name in the genesis event's stored bytes: no signature or
    // hash below the checkpoint is read, so only the names read finds it.
    assert_eq!(
        tamper(
            &db,
            "UPDATE journal SET signed_bytes = convert_to(replace(convert_from(signed_bytes, 'UTF8'), \
             '\"payload\":{', '\"payload\":{\"held_by\":\"human\",'), 'UTF8') \
             WHERE tenant_id = $1 AND seq = 1",
            tenant,
        )
        .await,
        1
    );
    let started = start(&store, &signing, None, None).await;
    started
        .fork_check
        .as_ref()
        .expect("no signature below the checkpoint is verified");
    let failure = started
        .former_names
        .as_ref()
        .expect_err("the names read finds the former name");
    assert!(failure.contains("held_by"), "{failure}");
    assert_eq!(started.journal_checks[0].names_read, at.seq);
    drop(started);
    drop(store);
    drop_db(&db).await;
}

/// d7j (605-4): a check that finds a chain failing at seq `s` deletes the
/// row at `s` or above, and keeps one below it.
#[tokio::test]
async fn a_run_that_finds_a_failing_event_deletes_the_checkpoint_above_it() {
    let signing = key();
    let Some((db, store, tenant)) = seeded(&signing, 2).await else {
        return;
    };
    let started = start(&store, &signing, None, None).await;
    started.fork_check.as_ref().expect("the chain verifies");
    drop(started);
    let at = head(&store, tenant).await;
    assert_eq!(
        store
            .journal_checkpoint(tenant)
            .await
            .expect("a read")
            .map(|r| r.seq),
        Some(at.seq)
    );
    assert_eq!(tamper(&db, BREAK_SEQ_2, tenant).await, 1);
    let keys = KeySet::new(vec![signing.verifying_key()]);
    let verifier = ChainVerifier::new(&store, &signing, None);
    let check = verifier.check_tenant(tenant, &keys, true, None).await;
    assert!(
        matches!(check.result, Err(ChainFailure::Break { seq: 2, .. })),
        "{:?}",
        check.result
    );
    assert_eq!(
        store.journal_checkpoint(tenant).await.expect("a read"),
        None,
        "the row above the break is deleted"
    );

    let first = store.events_range(tenant, 1, 1).await.expect("a read");
    let below = ChainHead {
        tenant_id: tenant,
        seq: 1,
        hash: first[0].hash,
    };
    store
        .write_journal_checkpoint(&verifier.checkpoint_row(&below, &names_map_digest()), true)
        .await
        .expect("written");
    let check = verifier.check_tenant(tenant, &keys, true, None).await;
    assert!(check.result.is_err());
    let row = store.journal_checkpoint(tenant).await.expect("a read");
    assert_eq!(row.map(|r| r.seq), Some(1), "the row below the break stays");
    drop(store);
    drop_db(&db).await;
}

/// d7j: a check stopped part way keeps the rows it wrote, and the next
/// start resumes from the last of them.
#[tokio::test]
async fn a_start_stopped_mid_check_resumes_from_its_last_checkpoint() {
    let signing = key();
    let Some((db, store, tenant)) = seeded(&signing, 3).await else {
        return;
    };
    // The check stops at seq 4: its event fails until it is put back.
    let original: Vec<u8> = {
        let page = store.events_range(tenant, 4, 1).await.expect("a read");
        page[0].sig.to_bytes().to_vec()
    };
    assert_eq!(
        tamper(
            &db,
            "UPDATE journal SET sig = (SELECT sig FROM journal WHERE tenant_id = $1 AND seq = 5) \
             WHERE tenant_id = $1 AND seq = 4",
            tenant,
        )
        .await,
        1
    );
    let keys = KeySet::new(vec![signing.verifying_key()]);
    let stopped = ChainVerifier::new(&store, &signing, None)
        .every(1)
        .check_tenant(tenant, &keys, false, None)
        .await;
    assert!(stopped.result.is_err(), "the check stops at seq 4");
    let row = store.journal_checkpoint(tenant).await.expect("a read");
    assert_eq!(
        row.map(|r| r.seq),
        Some(3),
        "the last row written before it"
    );
    let restore = format!(
        "UPDATE journal SET sig = '\\x{}'::bytea WHERE tenant_id = $1 AND seq = 4",
        hex::encode(&original)
    );
    assert_eq!(tamper(&db, &restore, tenant).await, 1);

    let started = start(&store, &signing, None, None).await;
    started.fork_check.as_ref().expect("the chain verifies");
    let check = &started.journal_checks[0];
    assert_eq!(check.checkpoint, CheckpointUse::Used);
    assert_eq!(check.from_seq, 4, "resumed from its last checkpoint");
    drop(started);
    drop(store);
    drop_db(&db).await;
}

// ---------------------------------------------------------------------------
// The pre-flight's routes (d7i)
// ---------------------------------------------------------------------------

/// d7i (605-5) and the note of 2026-12-06 on ADR-0097 answer 13: the
/// journal-key routes take the deployment token alone; every tenant's
/// bearer key and every per-tenant operator token is refused
/// `access.verb_ceiling`, and the token file is the owner's alone.
#[tokio::test]
async fn the_preflight_refuses_every_tenants_bearer_keys_and_per_tenant_operator_tokens() {
    let signing = key();
    let Some((db, store)) = fresh_store().await else {
        return;
    };
    let dir = token_dir();
    let first = start(&store, &signing, Some(&dir), None).await;
    let (admin, tenant) = tenant_with_events(&first, 0).await;
    drop(first);
    let started = start(&store, &signing, Some(&dir), None).await;
    let deployment = deployment_token(&dir);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = std::fs::metadata(dir.join("deployment.token"))
            .expect("the file")
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600, "owner-only");
    }
    let tenant_token = std::fs::read_to_string(dir.join(format!("{tenant}.token")))
        .expect("the tenant's token")
        .trim()
        .to_owned();
    let bearer = format!("Bearer {admin}");
    let routes = [
        ("POST", "/v2/operator/journal-key/verify".to_owned()),
        (
            "GET",
            format!("/v2/operator/journal-key/verify/{}", OsIds.new_id()),
        ),
        ("GET", "/v2/operator/journal-key".to_owned()),
    ];
    for (method, path) in &routes {
        let body = (*method == "POST").then(|| json!({ "full": false }));
        for headers in [
            vec![("authorization", bearer.as_str())],
            vec![
                ("authorization", bearer.as_str()),
                ("oml-operator-token", deployment.as_str()),
            ],
            vec![("oml-operator-token", tenant_token.as_str())],
        ] {
            let (status, _, answer) =
                send(&started.router, method, path, &headers, body.clone()).await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{method} {path}: {answer}");
            assert_eq!(code(&answer), "access.verb_ceiling", "{answer}");
        }
        let (status, _, answer) = send(&started.router, method, path, &[], body.clone()).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{answer}");
        assert_eq!(code(&answer), "auth.missing");
    }
    let (status, _, ready) = send(&started.router, "GET", "/readyz", &[], None).await;
    assert_eq!(status, StatusCode::OK, "{ready}");
    assert_eq!(ready["deployment_token"], "written");
    let done = run(&started.router, &deployment, json!({ "full": false })).await;
    assert_eq!(done["state"], "passed", "{done}");
    assert_eq!(
        done["chains"],
        json!({ "total": 1, "verified": 1 }),
        "counts only"
    );
    let (status, _, status_body) = send(
        &started.router,
        "GET",
        "/v2/operator/journal-key",
        &[("oml-operator-token", &deployment)],
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{status_body}");
    assert_eq!(status_body["writes_open"], true);
    assert_eq!(status_body["chains"]["current"], 1);
    assert_eq!(
        status_body["key_id"],
        key_fingerprint(&signing.verifying_key())
    );
    assert!(
        !status_body.to_string().contains(&tenant.to_string()),
        "no tenant id: {status_body}"
    );
    drop(started);
    let _ = std::fs::remove_dir_all(&dir);
    drop(store);
    drop_db(&db).await;
}

/// d7i: a `full` run starts at most once an hour per process; the next is
/// refused `journal.verify_rate_limited` with `Retry-After`.
#[tokio::test]
async fn a_second_full_run_within_the_hour_is_refused_rate_limited() {
    let signing = key();
    let Some((db, store, _tenant)) = seeded(&signing, 0).await else {
        return;
    };
    let router = routed(&store, &signing, true, "omlop_deployment");
    let done = run(&router, "omlop_deployment", json!({ "full": true })).await;
    assert_eq!(done["state"], "passed", "{done}");
    let (status, headers, body) = send(
        &router,
        "POST",
        "/v2/operator/journal-key/verify",
        &[("oml-operator-token", "omlop_deployment")],
        Some(json!({ "full": true })),
    )
    .await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS, "{body}");
    assert_eq!(code(&body), "journal.verify_rate_limited");
    let wait: u64 = headers["retry-after"]
        .to_str()
        .expect("ascii")
        .parse()
        .expect("seconds");
    assert!(wait > 3000 && wait <= 3600, "{wait}");
    let done = run(&router, "omlop_deployment", json!({ "full": false })).await;
    assert_eq!(
        done["state"], "passed",
        "a run from the checkpoints still runs"
    );
    drop(store);
    drop_db(&db).await;
}

/// d7i: the pre-flight is no admin act: it runs while writes are closed,
/// seals nothing on any chain and journals nothing.
#[tokio::test]
async fn the_preflight_runs_while_writes_are_closed_and_journals_nothing() {
    let signing = key();
    let Some((db, store, tenant)) = seeded(&signing, 1).await else {
        return;
    };
    let before = head(&store, tenant).await;
    let router = routed(&store, &signing, false, "omlop_deployment");
    let new = key();
    let done = run(
        &router,
        "omlop_deployment",
        json!({ "full": false, "rotation": rotation_body(&signing, &new, &signing) }),
    )
    .await;
    assert_eq!(done["state"], "passed", "{done}");
    assert_eq!(head(&store, tenant).await, before, "nothing is journalled");
    let (_, _, status) = send(
        &router,
        "GET",
        "/v2/operator/journal-key",
        &[("oml-operator-token", "omlop_deployment")],
        None,
    )
    .await;
    assert_eq!(status["writes_open"], false, "{status}");
    drop(store);
    drop_db(&db).await;
}

/// d7i: with `--rotation`, the running lead checks what the restart will:
/// a previous key that is not its own is `previous_key_mismatch`, a
/// cross-signature that does not name the new key `cross_sig_invalid`, and
/// its own key as the new one `same_key`.
#[tokio::test]
async fn the_preflight_refuses_a_previous_key_that_is_not_the_running_key() {
    let signing = key();
    let Some((db, store, _tenant)) = seeded(&signing, 0).await else {
        return;
    };
    let router = routed(&store, &signing, true, "omlop_deployment");
    let (new, stranger) = (key(), key());
    for (body, detail) in [
        (
            rotation_body(&stranger, &new, &stranger),
            "previous_key_mismatch",
        ),
        (
            rotation_body(&signing, &stranger, &signing),
            "cross_sig_invalid",
        ),
        (rotation_body(&signing, &signing, &signing), "same_key"),
    ] {
        let mut body = body;
        if detail == "cross_sig_invalid" {
            body["new_public_key"] = json!(hex::encode(new.verifying_key().as_bytes()));
        }
        let done = run(
            &router,
            "omlop_deployment",
            json!({ "full": false, "rotation": body }),
        )
        .await;
        assert_eq!(done["state"], "failed", "{done}");
        assert_eq!(done["detail"], detail, "{done}");
    }
    drop(store);
    drop_db(&db).await;
}

/// d7i: a tampered chain fails the pre-flight `previous_chain_unverified`,
/// and the run journals nothing.
#[tokio::test]
async fn the_preflight_names_previous_chain_unverified_on_a_tampered_chain_and_journals_nothing() {
    let signing = key();
    let Some((db, store, tenant)) = seeded(&signing, 1).await else {
        return;
    };
    assert_eq!(tamper(&db, BREAK_SEQ_2, tenant).await, 1);
    let before = head(&store, tenant).await;
    let router = routed(&store, &signing, true, "omlop_deployment");
    let new = key();
    let done = run(
        &router,
        "omlop_deployment",
        json!({ "full": false, "rotation": rotation_body(&signing, &new, &signing) }),
    )
    .await;
    assert_eq!(done["state"], "failed", "{done}");
    assert_eq!(done["detail"], "previous_chain_unverified", "{done}");
    assert_eq!(head(&store, tenant).await, before, "nothing is journalled");
    drop(store);
    drop_db(&db).await;
}

/// d7i: each tenant the pre-flight verifies gets its checkpoint, signed by
/// the running key, so the restart under the new key verifies only what
/// was written after it.
#[tokio::test]
async fn the_preflight_writes_each_verified_tenants_checkpoint() {
    let signing = key();
    let Some((db, store, tenant)) = seeded(&signing, 2).await else {
        return;
    };
    let wiped = tamper(
        &db,
        "DELETE FROM journal_verified WHERE tenant_id = $1",
        tenant,
    )
    .await;
    assert!(wiped <= 1);
    let router = routed(&store, &signing, true, "omlop_deployment");
    let new = key();
    let done = run(
        &router,
        "omlop_deployment",
        json!({ "full": false, "rotation": rotation_body(&signing, &new, &signing) }),
    )
    .await;
    assert_eq!(done["state"], "passed", "{done}");
    let at = head(&store, tenant).await;
    let row = store
        .journal_checkpoint(tenant)
        .await
        .expect("a read")
        .expect("the run writes the row");
    assert_eq!(row.seq, at.seq);
    assert_eq!(row.signer_key_id, key_fingerprint(&signing.verifying_key()));

    let previous = oml_app::app::PreviousJournalKey {
        public_key: signing.verifying_key(),
        cross_sig: Some(cross_sign_rotation(&signing, &new.verifying_key())),
    };
    let restarted = start(&store, &new, None, Some(previous)).await;
    restarted
        .fork_check
        .as_ref()
        .expect("the rotation verifies");
    let check = &restarted.journal_checks[0];
    assert_eq!(check.checkpoint, CheckpointUse::Used);
    assert!(
        check.from_seq > at.seq,
        "only the rotation and after: {check:?}"
    );
    drop(restarted);
    drop(store);
    drop_db(&db).await;
}

/// d7j (605-4): a run on the running server that finds a failing event
/// closes writes through the one writes-open state, detail
/// `chain_unverified`, and a write is then refused.
#[tokio::test]
async fn a_run_on_the_running_server_that_finds_a_failing_event_closes_writes() {
    let signing = key();
    let Some((db, store, tenant)) = seeded(&signing, 1).await else {
        return;
    };
    assert_eq!(tamper(&db, BREAK_SEQ_2, tenant).await, 1);
    let router = routed(&store, &signing, true, "omlop_deployment");
    let done = run(&router, "omlop_deployment", json!({ "full": false })).await;
    assert_eq!(done["state"], "failed", "{done}");
    assert_eq!(done["detail"], "chain_unverified", "{done}");
    let (_, _, status) = send(
        &router,
        "GET",
        "/v2/operator/journal-key",
        &[("oml-operator-token", "omlop_deployment")],
        None,
    )
    .await;
    assert_eq!(status["writes_open"], false, "{status}");
    assert_eq!(status["detail"], "chain_unverified", "{status}");
    let (status, _, ready) = send(&router, "GET", "/readyz", &[], None).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{ready}");
    assert_eq!(ready["checks"]["fork_check"], "failed");
    assert_eq!(
        ready["checks"]["journal_chain"], "chain_unverified",
        "{ready}"
    );
    let (status, headers, _) = send(&router, "GET", "/healthz", &[], None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        headers["oml-writes-closed"], "fork_check_failed; detail=chain_unverified",
        "the one writes-open state names the run's detail"
    );
    drop(store);
    drop_db(&db).await;
}

/// The run's state and the status route's `writes_open`, read together.
async fn run_and_writes(router: &Router, token: &str, run_id: &str) -> (Value, Value) {
    let (_, _, run) = send(
        router,
        "GET",
        &format!("/v2/operator/journal-key/verify/{run_id}"),
        &[("oml-operator-token", token)],
        None,
    )
    .await;
    let (_, _, status) = send(
        router,
        "GET",
        "/v2/operator/journal-key",
        &[("oml-operator-token", token)],
        None,
    )
    .await;
    (run, status)
}

/// d7j (605-4, journal-2): a run closes writes at the moment it finds a
/// failing event, before it checks the tenants after it: with the first of
/// two tenants broken and the second's check held, writes are closed while
/// the run is still running.
#[tokio::test]
async fn a_run_closes_writes_at_the_break_before_it_checks_the_next_tenant() {
    let signing = key();
    let Some((db, store, one)) = seeded(&signing, 1).await else {
        return;
    };
    let other = oml_server_lead::lead_app(&store, signing.clone())
        .bootstrap_tenant(&oml_app::types::BootstrapRequest {
            tenant_name: oml_app::domain::name::Name::parse("second-tenant").expect("a name"),
            admin_key_name: oml_app::domain::name::Name::parse("root-admin").expect("a name"),
            admin_principal: "platform/second".to_owned(),
        })
        .await
        .expect("a second tenant")
        .tenant_id;
    // Both rows written, then the chain checked first (by id) broken.
    let started = start(&store, &signing, None, None).await;
    started.fork_check.as_ref().expect("both chains verify");
    drop(started);
    let (first, second) = if one < other {
        (one, other)
    } else {
        (other, one)
    };
    assert_eq!(tamper(&db, BREAK_SEQ_2, first).await, 1);

    // The second tenant's row is locked, so its check waits at its write.
    let (head, _) = base_url()
        .rsplit_once('/')
        .map(|(h, p)| (h.to_owned(), p.to_owned()))
        .expect("DATABASE_URL names a database path");
    let mut holder = PgConnection::connect(&format!("{head}/{db}"))
        .await
        .expect("the superuser connects");
    holder.execute("BEGIN").await.expect("begin");
    sqlx::query("SELECT 1 FROM journal_verified WHERE tenant_id = $1 FOR UPDATE")
        .bind(second)
        .execute(&mut holder)
        .await
        .expect("the second tenant's row is held");

    let router = routed(&store, &signing, true, "omlop_deployment");
    let (status, _, started) = send(
        &router,
        "POST",
        "/v2/operator/journal-key/verify",
        &[("oml-operator-token", "omlop_deployment")],
        Some(json!({ "full": true })),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{started}");
    let run_id = started["run_id"].as_str().expect("a run id").to_owned();
    let mut seen = (Value::Null, Value::Null);
    for _ in 0..100 {
        seen = run_and_writes(&router, "omlop_deployment", &run_id).await;
        if seen.1["writes_open"] == false {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    let (run_now, status_now) = seen;
    assert_eq!(
        run_now["state"], "running",
        "the second tenant's check is still held: {run_now}"
    );
    assert_eq!(
        status_now["writes_open"], false,
        "writes close at the break, before the next tenant: {status_now}"
    );
    assert_eq!(status_now["detail"], "chain_unverified", "{status_now}");

    holder.execute("COMMIT").await.expect("the hold ends");
    let done = finished_run(&router, "omlop_deployment", &run_id).await;
    assert_eq!(done["state"], "failed", "{done}");
    assert_eq!(done["detail"], "chain_unverified", "{done}");
    drop(store);
    drop_db(&db).await;
}

/// d7j (605-4, journal-3): a check that cannot delete the row above a break
/// it found says so: the run answers `checkpoint_invalidate_failed`, writes
/// stay closed, and the row it could not delete is the one the doctor's
/// critical line warns the next start would trust.
#[tokio::test]
async fn a_run_whose_delete_above_the_break_fails_keeps_writes_closed_and_names_it() {
    let signing = key();
    let Some((db, store, tenant)) = seeded(&signing, 2).await else {
        return;
    };
    let started = start(&store, &signing, None, None).await;
    started.fork_check.as_ref().expect("the chain verifies");
    drop(started);
    let row = store
        .journal_checkpoint(tenant)
        .await
        .expect("a read")
        .expect("the start writes the row");
    assert_eq!(tamper(&db, BREAK_SEQ_2, tenant).await, 1);
    // Every delete of a checkpoint fails, as a lock timeout or a dropped
    // connection would fail it.
    let (head, _) = base_url()
        .rsplit_once('/')
        .map(|(h, p)| (h.to_owned(), p.to_owned()))
        .expect("DATABASE_URL names a database path");
    let mut superuser = PgConnection::connect(&format!("{head}/{db}"))
        .await
        .expect("the superuser connects");
    superuser
        .execute(
            "CREATE FUNCTION refuse_checkpoint_delete() RETURNS trigger LANGUAGE plpgsql AS \
             $$ BEGIN RAISE EXCEPTION 'test: the delete fails'; END $$; \
             CREATE TRIGGER refuse_checkpoint_delete BEFORE DELETE ON journal_verified \
             FOR EACH ROW EXECUTE FUNCTION refuse_checkpoint_delete()",
        )
        .await
        .expect("the delete is made to fail");
    superuser.close().await.expect("close");

    let keys = KeySet::new(vec![signing.verifying_key()]);
    let check = ChainVerifier::new(&store, &signing, None)
        .check_tenant(tenant, &keys, true, None)
        .await;
    assert!(
        matches!(check.result, Err(ChainFailure::Break { seq: 2, .. })),
        "{:?}",
        check.result
    );
    assert!(check.invalidate_failed, "the check names the failed delete");

    let router = routed(&store, &signing, true, "omlop_deployment");
    let done = run(&router, "omlop_deployment", json!({ "full": true })).await;
    assert_eq!(done["state"], "failed", "{done}");
    assert_eq!(done["detail"], "chain_unverified", "{done}");
    assert_eq!(done["checkpoint_invalidate_failed"], 1, "{done}");
    let (_, _, status) = send(
        &router,
        "GET",
        "/v2/operator/journal-key",
        &[("oml-operator-token", "omlop_deployment")],
        None,
    )
    .await;
    assert_eq!(status["writes_open"], false, "{status}");
    assert_eq!(
        status["last_run"]["checkpoint_invalidate_failed"], 1,
        "{status}"
    );
    assert_eq!(
        store
            .journal_checkpoint(tenant)
            .await
            .expect("a read")
            .map(|r| r.seq),
        Some(row.seq),
        "the row the delete could not remove"
    );
    drop(store);
    drop_db(&db).await;
}

/// d7i: `--full` ignores every checkpoint and verifies each chain from seq
/// 1.
#[tokio::test]
async fn a_full_verify_ignores_every_checkpoint() {
    let signing = key();
    let Some((db, store, tenant)) = seeded(&signing, 2).await else {
        return;
    };
    let started = start(&store, &signing, None, None).await;
    started.fork_check.as_ref().expect("the chain verifies");
    drop(started);
    let at = head(&store, tenant).await;
    let router = routed(&store, &signing, true, "omlop_deployment");
    let from_rows = run(&router, "omlop_deployment", json!({ "full": false })).await;
    assert_eq!(from_rows["events_verified"], 0, "{from_rows}");
    let full = run(&router, "omlop_deployment", json!({ "full": true })).await;
    assert_eq!(full["state"], "passed", "{full}");
    assert_eq!(full["events_verified"], at.seq, "every event: {full}");
    drop(store);
    drop_db(&db).await;
}

// ---------------------------------------------------------------------------
// The chain-unverified marker (d7j; the note of 2026-12-08 on ADR-0002, J6)
// ---------------------------------------------------------------------------

/// Every delete of a checkpoint in `db` fails, as a lock timeout or a
/// dropped connection would fail it.
async fn refuse_checkpoint_deletes(db: &str) {
    let (head, _) = base_url()
        .rsplit_once('/')
        .map(|(h, p)| (h.to_owned(), p.to_owned()))
        .expect("DATABASE_URL names a database path");
    let mut superuser = PgConnection::connect(&format!("{head}/{db}"))
        .await
        .expect("the superuser connects");
    superuser
        .execute(
            "CREATE FUNCTION refuse_checkpoint_delete() RETURNS trigger LANGUAGE plpgsql AS \
             $$ BEGIN RAISE EXCEPTION 'test: the delete fails'; END $$; \
             CREATE TRIGGER refuse_checkpoint_delete BEFORE DELETE ON journal_verified \
             FOR EACH ROW EXECUTE FUNCTION refuse_checkpoint_delete()",
        )
        .await
        .expect("the delete is made to fail");
    superuser.close().await.expect("close");
}

fn marker(dir: &std::path::Path, tenant: Uuid) -> std::path::PathBuf {
    dir.join(format!("{tenant}.chain_unverified"))
}

/// What `router`'s `/readyz` and status route say of the writes, read with
/// the deployment token `dir` holds.
async fn writes(router: &Router, dir: &std::path::Path) -> (Value, Value) {
    let token = deployment_token(dir);
    let (_, _, ready) = send(router, "GET", "/readyz", &[], None).await;
    let (status, _, journal) = send(
        router,
        "GET",
        "/v2/operator/journal-key",
        &[("oml-operator-token", &token)],
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{journal}");
    (ready, journal)
}

/// J6 (#615): a run that finds a break and cannot delete the checkpoint
/// above it writes the tenant's marker beside the deployment token, 0600,
/// naming the tenant alone; the restart that follows trusts the surviving
/// row and would verify past the break, but reads the marker before it
/// opens writes and keeps them closed as `chain_unverified`.
#[tokio::test]
async fn a_restart_after_a_failed_delete_above_a_break_keeps_writes_closed_by_its_marker() {
    let signing = key();
    let Some((db, store, tenant)) = seeded(&signing, 2).await else {
        return;
    };
    let dir = token_dir();
    let started = start(&store, &signing, Some(&dir), None).await;
    started.fork_check.as_ref().expect("the chain verifies");
    assert_eq!(tamper(&db, BREAK_SEQ_2, tenant).await, 1);
    refuse_checkpoint_deletes(&db).await;
    let done = run(
        &started.router,
        &deployment_token(&dir),
        json!({ "full": true }),
    )
    .await;
    assert_eq!(done["checkpoint_invalidate_failed"], 1, "{done}");
    drop(started);

    // The restart: the row above the break survives, so its check passes.
    let restarted = start(&store, &signing, Some(&dir), None).await;
    let (ready, journal) = writes(&restarted.router, &dir).await;
    assert_eq!(journal["writes_open"], false, "{journal}");
    assert_eq!(journal["detail"], "chain_unverified", "{journal}");
    assert_eq!(
        ready["checks"]["journal_chain"], "chain_unverified",
        "{ready}"
    );
    assert!(
        restarted.fork_check.is_err(),
        "the start names the marker: {:?}",
        restarted.fork_check
    );
    assert_eq!(journal["checkpoints"]["markers"], 1, "{journal}");
    let path = marker(&dir, tenant);
    let text = std::fs::read_to_string(&path).expect("the marker is written");
    assert!(text.contains(&tenant.to_string()), "{text}");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = std::fs::metadata(&path)
            .expect("its mode")
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600, "the marker is owner-only");
    }
    drop(restarted);
    drop(store);
    drop_db(&db).await;
    let _ = std::fs::remove_dir_all(&dir);
}

/// J6 (#615): a start reads the markers before it opens writes, and only a
/// passing full run, `oml doctor --journal-key --full`'s, removes them; the
/// start after it opens writes.
#[tokio::test]
async fn a_passing_full_run_removes_the_marker_and_the_next_start_opens_writes() {
    let signing = key();
    let Some((db, store, tenant)) = seeded(&signing, 1).await else {
        return;
    };
    let dir = token_dir();
    std::fs::create_dir_all(&dir).expect("the token directory");
    std::fs::write(marker(&dir, tenant), format!("tenant {tenant}\n")).expect("a marker");
    let started = start(&store, &signing, Some(&dir), None).await;
    let (_, journal) = writes(&started.router, &dir).await;
    assert_eq!(journal["writes_open"], false, "{journal}");
    assert_eq!(journal["detail"], "chain_unverified", "{journal}");

    let token = deployment_token(&dir);
    let partial = run(&started.router, &token, json!({ "full": false })).await;
    assert_eq!(partial["state"], "passed", "{partial}");
    assert!(
        marker(&dir, tenant).exists(),
        "a run that is not full leaves the marker"
    );
    let full = run(&started.router, &token, json!({ "full": true })).await;
    assert_eq!(full["state"], "passed", "{full}");
    assert!(
        !marker(&dir, tenant).exists(),
        "a passing full run removes the marker"
    );
    let (_, journal) = writes(&started.router, &dir).await;
    assert_eq!(journal["checkpoints"]["markers"], 0, "{journal}");
    drop(started);

    let restarted = start(&store, &signing, Some(&dir), None).await;
    restarted.fork_check.as_ref().expect("no marker is left");
    let (_, journal) = writes(&restarted.router, &dir).await;
    assert_eq!(journal["writes_open"], true, "{journal}");
    drop(restarted);
    drop(store);
    drop_db(&db).await;
    let _ = std::fs::remove_dir_all(&dir);
}

/// J6 (#615): a marker naming a tenant the server does not hold, as a
/// removed tenants row would leave it, is named and keeps writes closed; a
/// passing full run, which verified no chain of that tenant, leaves it.
#[tokio::test]
async fn a_marker_for_a_tenant_the_server_does_not_hold_is_named_and_keeps_writes_closed() {
    let signing = key();
    let Some((db, store, _)) = seeded(&signing, 1).await else {
        return;
    };
    let dir = token_dir();
    std::fs::create_dir_all(&dir).expect("the token directory");
    let unknown = Uuid::from_u128(0x0193_a5c0_0000_7000_8000_0000_0000_0042);
    std::fs::write(marker(&dir, unknown), format!("tenant {unknown}\n")).expect("a marker");
    let started = start(&store, &signing, Some(&dir), None).await;
    assert!(started.fork_check.is_err(), "{:?}", started.fork_check);
    let (_, journal) = writes(&started.router, &dir).await;
    assert_eq!(journal["writes_open"], false, "{journal}");
    assert_eq!(journal["detail"], "chain_unverified", "{journal}");
    assert_eq!(journal["checkpoints"]["markers"], 1, "{journal}");
    assert_eq!(journal["checkpoints"]["markers_unknown"], 1, "{journal}");

    let full = run(
        &started.router,
        &deployment_token(&dir),
        json!({ "full": true }),
    )
    .await;
    assert_eq!(full["state"], "passed", "{full}");
    assert!(
        marker(&dir, unknown).exists(),
        "no run verified that tenant's chain, so its marker stays"
    );
    drop(started);
    drop(store);
    drop_db(&db).await;
    let _ = std::fs::remove_dir_all(&dir);
}

/// J6 (#615): a marker that cannot be written is named, and writes stay
/// closed for the process: the run that found the break counts it on the
/// status route.
#[tokio::test]
async fn a_marker_that_cannot_be_written_is_named_and_writes_stay_closed() {
    let signing = key();
    let Some((db, store, tenant)) = seeded(&signing, 2).await else {
        return;
    };
    let dir = token_dir();
    let started = start(&store, &signing, Some(&dir), None).await;
    started.fork_check.as_ref().expect("the chain verifies");
    assert_eq!(tamper(&db, BREAK_SEQ_2, tenant).await, 1);
    refuse_checkpoint_deletes(&db).await;
    // A directory in the marker's place: no file can be renamed over it.
    std::fs::create_dir_all(marker(&dir, tenant).join("in-the-way")).expect("a blocker");
    let done = run(
        &started.router,
        &deployment_token(&dir),
        json!({ "full": true }),
    )
    .await;
    assert_eq!(done["checkpoint_invalidate_failed"], 1, "{done}");
    let (_, journal) = writes(&started.router, &dir).await;
    assert_eq!(journal["writes_open"], false, "{journal}");
    assert_eq!(journal["checkpoints"]["marker_unwritten"], 1, "{journal}");
    drop(started);
    drop(store);
    drop_db(&db).await;
    let _ = std::fs::remove_dir_all(&dir);
}

/// J6 (journal-8): a run that finds a break and deletes the checkpoint
/// above it still writes the tenant's marker, so a database writer that
/// puts the deleted row back, validly signed by the lead, does not reopen
/// writes at the restart that trusts it.
#[tokio::test]
async fn a_restart_after_the_deleted_checkpoint_is_put_back_keeps_writes_closed_by_its_marker() {
    let signing = key();
    let Some((db, store, tenant)) = seeded(&signing, 2).await else {
        return;
    };
    let dir = token_dir();
    let started = start(&store, &signing, Some(&dir), None).await;
    started.fork_check.as_ref().expect("the chain verifies");
    let row = store
        .journal_checkpoint(tenant)
        .await
        .expect("a read")
        .expect("the start writes the row");
    assert_eq!(tamper(&db, BREAK_SEQ_2, tenant).await, 1);
    let done = run(
        &started.router,
        &deployment_token(&dir),
        json!({ "full": true }),
    )
    .await;
    assert_eq!(done["detail"], "chain_unverified", "{done}");
    assert_eq!(done["checkpoint_invalidate_failed"], 0, "{done}");
    assert_eq!(
        store.journal_checkpoint(tenant).await.expect("a read"),
        None,
        "the delete above the break succeeds"
    );
    drop(started);
    // A database writer puts the deleted row back.
    store
        .write_journal_checkpoint(&row, true)
        .await
        .expect("the row is put back");

    let restarted = start(&store, &signing, Some(&dir), None).await;
    let (ready, journal) = writes(&restarted.router, &dir).await;
    assert_eq!(journal["writes_open"], false, "{journal}");
    assert_eq!(journal["detail"], "chain_unverified", "{journal}");
    assert_eq!(
        ready["checks"]["journal_chain"], "chain_unverified",
        "{ready}"
    );
    assert!(marker(&dir, tenant).exists(), "the run wrote the marker");
    drop(restarted);
    drop(store);
    drop_db(&db).await;
    let _ = std::fs::remove_dir_all(&dir);
}
