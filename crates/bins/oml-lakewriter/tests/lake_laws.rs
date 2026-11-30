//! The lake writer's laws (ADR-0003, ADR-0060 d18), against a throwaway
//! PostgreSQL cluster at `DATABASE_URL` (a superuser, as the oml-pg suite
//! takes) and a lake under the target's temp directory:
//!
//! - no serving or client binary can reach the lake: the lead, the HTTP
//!   transport and the CLI depend on no lake crate (ADR-0003 d1, ADR-0013 d1);
//! - a drained lake holds every outbox event once and every promoted version
//!   sealed, and a replay from a reset frontier writes no row twice;
//! - a second writer is refused the lease, and two writers past the lease
//!   still write no row twice;
//! - an erased version's body opens under no key in any lake version, its
//!   text is in no lake file, and VACUUM removes its old ciphertext;
//! - each tenant's prefix holds only that tenant's rows;
//! - a crash between tables, or one that leaves an uncommitted data file,
//!   replays to the same lake;
//! - recall telemetry reaches the lake as counts without query text, for
//!   the 30 days Postgres keeps;
//! - bench results load once however often they are loaded, and every named
//!   query runs.

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use deltalake::arrow::array::Array as _;
use oml_app::App;
use oml_app::domain::name::Name;
use oml_app::domain::{MemoryKind, Role};
use oml_app::doubles::{FixedClock, MarkerScanner, MemSigner, SeqIdGen};
use oml_app::types::{BootstrapRequest, GrantRequest, IssueKeyRequest, SubmitRequest, Verdict};
use oml_lake::crypto::{Kek, Keyring};
use oml_lake::table::{BRONZE_EVENTS, GOLD_LINEAGE, LAKE_BATCHES, RECALL_DAILY, SILVER_CLAIMS};
use oml_lake::{Lake, Prefix};
use oml_lakewriter::source::{Lease, Source};
use oml_lakewriter::{RotateError, Settings, Writer, load_bench, rotate_kek};
use oml_pg::PgStore;
use sqlx::postgres::PgConnection;
use sqlx::{Connection as _, Executor as _};
use uuid::Uuid;

type TestApp = App<PgStore, MemSigner, FixedClock, SeqIdGen, MarkerScanner>;

const PASSWORD: &str = "oml_test_lake";
static N: AtomicU64 = AtomicU64::new(0);

fn base_url() -> Option<String> {
    std::env::var("DATABASE_URL").ok()
}

/// `db` at `DATABASE_URL`'s host as `role`.
fn url(db: &str, role: &str) -> String {
    let base = base_url().expect("DATABASE_URL");
    let (scheme, rest) = base.split_once("://").expect("a postgres URL");
    let (_, host_path) = rest.rsplit_once('@').expect("a user");
    let (host, _) = host_path.split_once('/').expect("a database");
    format!("{scheme}://{role}:{PASSWORD}@{host}/{db}")
}

/// A database migrated through its owner, with a serving role and a lake
/// role of its own granted by the writer's own grant step (ADR-0060 d13).
struct World {
    db: String,
    store: PgStore,
    app: TestApp,
    lake_url: String,
    lake_dir: PathBuf,
}

impl World {
    /// `None` when no superuser cluster is named: the law prints that it did
    /// not run, and fails under `OML_TEST_REQUIRE_SPLIT=1` as CI sets it.
    async fn new(tag: &str) -> Option<Self> {
        let Some(base) = base_url() else {
            assert!(
                std::env::var("OML_TEST_REQUIRE_SPLIT").as_deref() != Ok("1"),
                "DATABASE_URL is required"
            );
            println!("did not run: no DATABASE_URL");
            return None;
        };
        let db = format!(
            "oml_lake_{}_{}_{tag}",
            std::process::id(),
            N.fetch_add(1, Ordering::SeqCst)
        );
        let mut admin = PgConnection::connect(&base).await.expect("admin");
        for role in ["owner", "serving", "lake"] {
            admin
                .execute(format!("CREATE ROLE {db}_{role} LOGIN PASSWORD '{PASSWORD}'").as_str())
                .await
                .expect("role");
        }
        admin
            .execute(format!("CREATE DATABASE {db} OWNER {db}_owner").as_str())
            .await
            .expect("database");
        let owner = url(&db, &format!("{db}_owner"));
        let store = PgStore::connect(&url(&db, &format!("{db}_serving")))
            .await
            .expect("serving")
            .with_owner_url(&owner);
        store.migrate(&owner).await.expect("migrations");
        Source::grant(&owner, &format!("{db}_lake"))
            .await
            .expect("lake grants");
        let app = App::new(
            store.clone(),
            MemSigner::new(oml_port_contracts::TEST_SEED),
            FixedClock::new(),
            SeqIdGen::new(),
            MarkerScanner::default(),
        );
        let lake_dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(&db);
        let _ = std::fs::remove_dir_all(&lake_dir);
        Some(Self {
            lake_url: url(&db, &format!("{db}_lake")),
            db,
            store,
            app,
            lake_dir,
        })
    }

    fn lake(&self) -> Lake {
        Lake::at(self.lake_dir.to_str().expect("utf-8 path")).expect("lake")
    }

    async fn writer(&self) -> Writer {
        self.writer_with(keyring()).await
    }

    async fn writer_with(&self, keys: Keyring) -> Writer {
        let src = Source::connect(&self.lake_url)
            .await
            .expect("lake role connects");
        Writer::new(src, self.lake(), keys, Settings { max_batch: 10 })
    }

    async fn owner(&self) -> PgConnection {
        PgConnection::connect(&url(&self.db, &format!("{}_owner", self.db)))
            .await
            .expect("owner")
    }

    async fn drop(self) {
        drop(self.store);
        let _ = std::fs::remove_dir_all(&self.lake_dir);
        if let Some(base) = base_url()
            && let Ok(mut admin) = PgConnection::connect(&base).await
        {
            let db = &self.db;
            let _ = admin
                .execute(format!("DROP DATABASE IF EXISTS {db} WITH (FORCE)").as_str())
                .await;
            for role in ["owner", "serving", "lake"] {
                let _ = admin
                    .execute(format!("DROP ROLE IF EXISTS {db}_{role}").as_str())
                    .await;
            }
        }
    }
}

fn kek() -> Kek {
    Kek::from_file_bytes(&[0x42_u8; 32]).expect("kek")
}

fn keyring() -> Keyring {
    Keyring::single(kek())
}

/// A tenant with one workspace, a writer and a reviewer key, and `n`
/// promoted memories whose bodies carry `canary` and their index; every
/// third derives from the first. Returns (tenant, promoted ids).
async fn tenant(app: &TestApp, name: &str, canary: &str, n: usize) -> (Uuid, Vec<Uuid>) {
    let c = tenant_crew(app, name, canary, n).await;
    (c.tenant, c.ids)
}

/// [`tenant`], with its admin key's value: the key the fix acts take,
/// linked to the person `alice`, as an admin fix requires (ADR-0089, the
/// operator's decision of 2026-11-19).
async fn tenant_admin(
    app: &TestApp,
    name: &str,
    canary: &str,
    n: usize,
) -> (Uuid, Vec<Uuid>, String) {
    let c = fix_crew(app, name, canary, n).await;
    (c.tenant, c.ids, c.admin)
}

/// A tenant built by [`tenant_crew`]: its id, its `n` promoted versions,
/// and the values of its admin, writer and reviewer keys.
struct Crew {
    tenant: Uuid,
    ids: Vec<Uuid>,
    admin: String,
    writer: String,
    reviewer: String,
}

/// [`tenant`], with the admin's, the writer's and the reviewer's key values.
async fn tenant_crew(app: &TestApp, name: &str, canary: &str, n: usize) -> Crew {
    crew_for(app, name, canary, n, false).await
}

/// [`tenant_crew`], its admin key linked to `alice`, so it takes fixes.
async fn fix_crew(app: &TestApp, name: &str, canary: &str, n: usize) -> Crew {
    crew_for(app, name, canary, n, true).await
}

async fn crew_for(app: &TestApp, name: &str, canary: &str, n: usize, person: bool) -> Crew {
    let boot = app
        .bootstrap_tenant_for(
            &BootstrapRequest {
                tenant_name: Name::parse(name).expect("name"),
                admin_key_name: Name::parse(&format!("{name}-admin")).expect("name"),
                admin_principal: format!("{name}-admin"),
            },
            person
                .then(|| oml_app::types::BootstrapPerson {
                    user: Name::parse("alice").expect("name"),
                    email: oml_app::domain::web::Email::parse("alice@example.com")
                        .expect("an email"),
                })
                .as_ref(),
        )
        .await
        .expect("bootstrap");
    let admin = &boot.admin_key.value;
    let crew = app
        .create_workspace(
            admin,
            &Name::parse("crew").expect("name"),
            Some(boot.root_workspace_id.into()),
            None,
        )
        .await
        .expect("workspace")
        .workspace
        .workspace_id;
    let issue = |role: Role, principal: &str, key: &str| IssueKeyRequest {
        profile: None,
        role,
        name: Name::parse(key).expect("name"),
        principal: principal.to_owned(),
        used_by: None,
        default_workspace: None,
        crew: None,
        grants: vec![GrantRequest {
            node: crew.into(),
            role,
            deny: Vec::new(),
            covers: oml_app::domain::access::Covers::Subtree,
            create: false,
        }],
        connect_code: false,
        user: None,
        guardrail_scope: None,
        expiry: None,
        requests_per_minute: None,
        person: None,
        create_workspaces: Vec::new(),
        binding: None,
    };
    let writer = app
        .issue_key(
            admin,
            &issue(
                Role::Submitter,
                &format!("{name}-wanda"),
                &format!("{name}-w"),
            ),
        )
        .await
        .expect("submitter");
    let reviewer = app
        .issue_key(
            admin,
            &issue(
                Role::Reviewer,
                &format!("{name}-dana"),
                &format!("{name}-d"),
            ),
        )
        .await
        .expect("reviewer");
    let mut ids = Vec::new();
    for i in 0..n {
        let req = SubmitRequest {
            format: None,
            title: None,
            on_similar: Default::default(),
            origin: None,
            idempotency_key: format!("{name}-{i}"),
            claim_key: Some(format!("claim-{i}")),
            verb: None,
            kind: MemoryKind::Memory,
            body: format!("{canary} number {i}"),
            workspace: None,
            derives_from: if i % 3 == 2 { vec![ids[0]] } else { Vec::new() },
            severity: None,
            rule: None,
            kind_fields: None,
            anchor: None,
            valid_from: None,
            valid_until: None,
        };
        let id = app
            .submit_memory(&writer.value, &req)
            .await
            .expect("submit")
            .receipt
            .memory_id;
        app.post_verdict(&reviewer.value, id, Verdict::Approve, None)
            .await
            .expect("approve");
        ids.push(id);
    }
    Crew {
        tenant: boot.tenant_id,
        ids,
        admin: admin.clone(),
        writer: writer.value.clone(),
        reviewer: reviewer.value.clone(),
    }
}

/// `act` on `artifact` through the one surface that demotes or erases, the
/// admin fix act (ADR-0089 d16; #502). An erase journals `lifecycle.erase`
/// naming every version of the claim, at once, since the tenant has only
/// ever had one admin person (ADR-0097 d4, d10).
async fn fix(app: &TestApp, admin: &str, act: oml_app::types::FixAct, artifact: Uuid) {
    app.admin_fix(
        admin,
        &oml_app::app::FixRequest {
            act,
            target: artifact,
            reason: "ticket 41: the claim is wrong in production".to_owned(),
            body: None,
            title: None,
        },
    )
    .await
    .expect("the fix");
}

async fn erase(app: &TestApp, admin: &str, artifact: Uuid) {
    fix(app, admin, oml_app::types::FixAct::Erase, artifact).await;
}

async fn count(lake: &Lake, sql: &str) -> i64 {
    let batches = oml_lake::query::run(lake, sql).await.expect("query");
    let batch = batches.iter().find(|b| b.num_rows() > 0).expect("a row");
    batch
        .column(0)
        .as_any()
        .downcast_ref::<deltalake::arrow::array::Int64Array>()
        .expect("a count")
        .value(0)
}

async fn outbox_rows(w: &World, tenant: Uuid) -> i64 {
    let mut c = w.owner().await;
    let mut tx = c.begin().await.expect("tx");
    sqlx::query("SELECT set_config('oml.tenant_id', $1, true)")
        .bind(tenant.to_string())
        .execute(&mut *tx)
        .await
        .expect("tenant");
    let n = sqlx::query_scalar("SELECT count(*) FROM outbox WHERE tenant_id = $1")
        .bind(tenant)
        .fetch_one(&mut *tx)
        .await
        .expect("count");
    tx.rollback().await.expect("rollback");
    n
}

// ---------------------------------------------------------------------------

/// The normal-dependency closure of `package` in `cargo metadata`.
fn closure(meta: &serde_json::Value, package: &str) -> BTreeSet<String> {
    let nodes = meta["resolve"]["nodes"].as_array().expect("resolve");
    let name_of = |id: &str| id.to_owned();
    let root = meta["packages"]
        .as_array()
        .expect("packages")
        .iter()
        .find(|p| p["name"] == package)
        .and_then(|p| p["id"].as_str())
        .expect("package")
        .to_owned();
    let mut seen = BTreeSet::new();
    let mut stack = vec![root];
    while let Some(id) = stack.pop() {
        if !seen.insert(name_of(&id)) {
            continue;
        }
        let node = nodes.iter().find(|n| n["id"] == id.as_str()).expect("node");
        for dep in node["deps"].as_array().into_iter().flatten() {
            let normal = dep["dep_kinds"]
                .as_array()
                .into_iter()
                .flatten()
                .any(|k| k["kind"].is_null());
            if normal {
                stack.push(dep["pkg"].as_str().expect("pkg").to_owned());
            }
        }
    }
    seen
}

#[test]
fn no_serving_or_client_binary_depends_on_a_lake_crate() {
    let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".to_owned());
    let out = std::process::Command::new(cargo)
        .args(["metadata", "--format-version", "1"])
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .output()
        .expect("cargo metadata");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let meta: serde_json::Value = serde_json::from_slice(&out.stdout).expect("json");
    let reaches = |package: &str| {
        closure(&meta, package)
            .into_iter()
            .filter(|id| {
                ["oml-lake", "deltalake", "datafusion"]
                    .iter()
                    .any(|n| id.contains(&format!("#{n}@")) || id.contains(&format!("/{n}#")))
            })
            .collect::<Vec<String>>()
    };
    // The detector sees the one binary that does reach the lake.
    assert!(
        !reaches("oml-lakewriter").is_empty(),
        "the detector finds the lake writer's lake crates"
    );
    for package in [
        "oml-server-lead",
        "oml-transport-http",
        "oml-cli",
        "oml-app",
        "oml-pg",
    ] {
        let reached = reaches(package);
        assert!(
            reached.is_empty(),
            "{package} reaches the lake through {reached:?}"
        );
    }
    // And no source outside the two lake crates names the lake crate.
    let crates = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut stack = vec![crates];
    while let Some(dir) = stack.pop() {
        for e in std::fs::read_dir(&dir).expect("read") {
            let p = e.expect("entry").path();
            let s = p.to_string_lossy();
            if s.contains("oml-lake") {
                continue;
            }
            if p.is_dir() {
                stack.push(p);
            } else if p.extension().is_some_and(|x| x == "rs" || x == "toml") {
                let text = std::fs::read_to_string(&p).expect("source");
                assert!(
                    !text.contains("oml_lake")
                        && !text.contains("oml-lake")
                        && !text.contains("deltalake"),
                    "{} names the lake",
                    p.display()
                );
            }
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_drained_lake_holds_every_event_once_and_a_replay_from_a_reset_frontier_writes_nothing_twice()
 {
    let Some(w) = World::new("replay").await else {
        return;
    };
    let (t, ids) = tenant(&w.app, "acme", "replay canary", 12).await;
    let mut writer = w.writer().await;
    let batches = writer.catch_up().await.expect("drain");
    assert!(batches.len() > 1, "a 10-seq batch cap cuts several batches");
    let lake = w.lake();
    let events = outbox_rows(&w, t).await;
    assert_eq!(count(&lake, "SELECT count(*) FROM events").await, events);
    assert_eq!(
        count(&lake, "SELECT count(DISTINCT outbox_seq) FROM events").await,
        events
    );
    assert_eq!(
        count(&lake, "SELECT count(*) FROM claims").await,
        ids.len() as i64
    );
    assert_eq!(
        count(
            &lake,
            "SELECT count(*) FROM claims WHERE state = 'promoted' AND body_ciphertext IS NOT NULL"
        )
        .await,
        ids.len() as i64
    );
    assert_eq!(
        count(
            &lake,
            "SELECT count(*) FROM lineage WHERE edge_label = 'derives_from'"
        )
        .await,
        4
    );
    assert!(writer.drain_once().await.expect("idle").is_none());

    // The frontier lost, as if the batches table never committed: every
    // table skips what its own transaction version already holds.
    std::fs::remove_dir_all(lake.dir(Prefix::Provider, &LAKE_BATCHES)).expect("reset");
    let mut again = w.writer().await;
    let replayed = again.catch_up().await.expect("replay");
    assert!(!replayed.is_empty());
    assert!(
        replayed.iter().all(|b| b.rows.values().all(|n| *n == 0)),
        "{replayed:?}"
    );
    assert_eq!(count(&lake, "SELECT count(*) FROM events").await, events);
    assert_eq!(
        count(&lake, "SELECT count(*) FROM claims").await,
        ids.len() as i64
    );

    // Every named query runs over it.
    for q in oml_lake::query::QUERIES {
        oml_lake::query::run(&lake, q.sql)
            .await
            .unwrap_or_else(|e| panic!("{}: {e}", q.name));
    }
    w.drop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_second_writer_is_refused_the_lease_and_two_writers_past_it_write_no_row_twice() {
    let Some(w) = World::new("fence").await else {
        return;
    };
    let first = Lease::try_acquire(&w.lake_url)
        .await
        .expect("connect")
        .expect("the lease");
    assert!(
        Lease::try_acquire(&w.lake_url)
            .await
            .expect("connect")
            .is_none(),
        "a second writer is refused while the first holds it"
    );
    assert!(w.writer().await.src.lease_held().await.expect("read"));
    let (t, ids) = tenant(&w.app, "acme", "fence canary", 8).await;
    // Two writers that both believe they hold the lease, racing.
    let (mut a, mut b) = (w.writer().await, w.writer().await);
    let (ra, rb) = tokio::join!(a.catch_up(), b.catch_up());
    // A loser may fail its commit on the transaction conflict; it never
    // writes a row twice, and a later drain completes the lake.
    let _ = (ra, rb);
    let mut c = w.writer().await;
    c.catch_up().await.expect("the survivor completes");
    let lake = w.lake();
    let events = outbox_rows(&w, t).await;
    assert_eq!(count(&lake, "SELECT count(*) FROM events").await, events);
    assert_eq!(
        count(&lake, "SELECT count(*) FROM claims").await,
        ids.len() as i64
    );
    first.release().await.expect("release");
    assert!(
        Lease::try_acquire(&w.lake_url)
            .await
            .expect("connect")
            .is_some()
    );
    w.drop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_erased_body_opens_in_no_lake_version_its_text_is_in_no_lake_file_and_vacuum_removes_its_ciphertext()
 {
    let Some(w) = World::new("erase").await else {
        return;
    };
    let canary = "erase-canary-7f3a";
    let (t, ids, admin) = tenant_admin(&w.app, "acme", canary, 3).await;
    let mut writer = w.writer().await;
    writer.catch_up().await.expect("drain");
    let lake = w.lake();
    let sealed_before = sealed(&lake, ids[0]).await.expect("a sealed body");
    let opened = writer
        .open_body(t, ids[0], &sealed_before)
        .await
        .expect("read");
    assert_eq!(
        opened.as_deref(),
        Some(format!("{canary} number 0").as_bytes())
    );

    erase(&w.app, &admin, ids[0]).await;
    writer.catch_up().await.expect("drain the erase");
    assert_eq!(
        count(&lake, &format!("SELECT count(*) FROM claims WHERE artifact_id = '{}' AND state = 'erased' AND body_ciphertext IS NULL", ids[0])).await,
        1
    );
    // The pre-erase ciphertext is still in an old table version until
    // VACUUM, and opens under no key: the key is destroyed.
    assert_eq!(
        writer
            .open_body(t, ids[0], &sealed_before)
            .await
            .expect("read"),
        None
    );
    let mut c = w.owner().await;
    let mut tx = c.begin().await.expect("tx");
    sqlx::query("SELECT set_config('oml.tenant_id', $1, true)")
        .bind(t.to_string())
        .execute(&mut *tx)
        .await
        .expect("t");
    let wrapped: Option<Vec<u8>> = sqlx::query_scalar(
        "SELECT wrapped_dek FROM artifact_keys WHERE tenant_id = $1 AND artifact_id = $2",
    )
    .bind(t)
    .bind(ids[0])
    .fetch_one(&mut *tx)
    .await
    .expect("key row");
    assert!(wrapped.is_none(), "the data key is destroyed");
    tx.rollback().await.expect("rollback");
    // The other versions still open.
    let other = sealed(&lake, ids[1]).await.expect("sealed");
    assert!(
        writer
            .open_body(t, ids[1], &other)
            .await
            .expect("read")
            .is_some()
    );
    // No lake file, data or log, holds the text.
    assert!(files_holding(&lake, canary.as_bytes()).is_empty());
    assert!(
        !files_holding(&lake, &sealed_before).is_empty(),
        "an old version still holds the ciphertext before VACUUM"
    );
    writer
        .maintain(std::time::Duration::ZERO)
        .await
        .expect("maintain");
    assert!(
        files_holding(&lake, &sealed_before).is_empty(),
        "VACUUM removed the old ciphertext"
    );
    // Maintenance kept the transaction versions: a replay still skips.
    std::fs::remove_dir_all(lake.dir(Prefix::Provider, &LAKE_BATCHES)).expect("reset");
    let replay = w.writer().await.catch_up().await.expect("replay");
    assert!(
        replay.iter().all(|b| b.rows.values().all(|n| *n == 0)),
        "{replay:?}"
    );
    w.drop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_demoted_version_reaches_silver_as_demoted_and_keeps_its_sealed_body() {
    let Some(w) = World::new("demote").await else {
        return;
    };
    let canary = "demote-canary-2b9e";
    let (t, ids, admin) = tenant_admin(&w.app, "acme", canary, 2).await;
    let mut writer = w.writer().await;
    writer.catch_up().await.expect("drain");
    let lake = w.lake();
    fix(
        &w.app,
        admin.as_str(),
        oml_app::types::FixAct::Demote,
        ids[0],
    )
    .await;
    writer.catch_up().await.expect("drain the demotion");
    assert_eq!(
        count(&lake, &format!("SELECT count(*) FROM claims WHERE artifact_id = '{}' AND state = 'demoted' AND body_ciphertext IS NOT NULL", ids[0])).await,
        1,
        "R4: the demoted version keeps its sealed body"
    );
    let sealed_body = sealed(&lake, ids[0]).await.expect("sealed");
    assert_eq!(
        writer
            .open_body(t, ids[0], &sealed_body)
            .await
            .expect("read")
            .as_deref(),
        Some(format!("{canary} number 0").as_bytes())
    );
    w.drop().await;
}

/// A successor of `target`, version `expected + 1`, by the crew's writer,
/// left held; approved by its reviewer when `approve` is set.
async fn successor(
    app: &TestApp,
    c: &Crew,
    target: Uuid,
    expected: u32,
    body: &str,
    approve: bool,
) -> Uuid {
    let id = app
        .supersede(
            c.writer.as_str(),
            &oml_app::types::SupersedeRequest {
                idempotency_key: format!("succ-{target}-{expected}"),
                on_similar: Default::default(),
                target_id: target,
                body: body.to_owned(),
                kind: None,
                retirement: false,
                derives_from: Vec::new(),
                reason: None,
                workspace: None,
                refuse_vocabulary_target: false,
                severity: None,
                rule: None,
                kind_fields: None,
                valid_from: None,
                valid_until: None,
                anchor: None,
                format: None,
                title: None,
                origin: None,
                expected_version: expected,
            },
        )
        .await
        .expect("supersede")
        .receipt
        .memory_id;
    if approve {
        app.post_verdict(c.reviewer.as_str(), id, Verdict::Approve, None)
            .await
            .expect("approve");
    }
    id
}

/// Each silver row of `ids`: (artifact, state, retracted_at is null,
/// ciphertext is null), by artifact.
async fn silver_rows(lake: &Lake, ids: &[Uuid]) -> Vec<(String, String, bool, bool)> {
    let list = ids
        .iter()
        .map(|i| format!("'{i}'"))
        .collect::<Vec<_>>()
        .join(", ");
    let batches = oml_lake::query::run(
        lake,
        &format!(
            "SELECT artifact_id, state, retracted_at IS NULL, body_ciphertext IS NULL \
               FROM claims WHERE artifact_id IN ({list}) ORDER BY artifact_id"
        ),
    )
    .await
    .expect("query");
    let mut out = Vec::new();
    for b in &batches {
        let text = |i: usize| {
            let col = deltalake::arrow::compute::cast(
                b.column(i),
                &deltalake::arrow::datatypes::DataType::Utf8,
            )
            .expect("cast");
            col.as_any()
                .downcast_ref::<deltalake::arrow::array::StringArray>()
                .expect("text")
                .clone()
        };
        let flag = |i: usize| {
            b.column(i)
                .as_any()
                .downcast_ref::<deltalake::arrow::array::BooleanArray>()
                .expect("a flag")
                .clone()
        };
        let (a, st, r, c) = (text(0), text(1), flag(2), flag(3));
        for row in 0..b.num_rows() {
            out.push((
                a.value(row).to_owned(),
                st.value(row).to_owned(),
                r.value(row),
                c.value(row),
            ));
        }
    }
    out.sort();
    out
}

/// Over a claim of three versions, `v1` promoted and replaced, `v2` the tip
/// and `v3` held: demoting `v2` returns `v1` to silver as `promoted`, not
/// retracted; erasing the claim then writes every version's key destroyed,
/// dead-letters nothing, and leaves `v1` and `v2` in silver `erased` with no
/// ciphertext (ADR-0089 d16; ADR-0005 d2).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_demotion_returns_the_restored_version_to_silver_and_an_erasure_then_erases_every_version()
 {
    let Some(w) = World::new("demerase").await else {
        return;
    };
    let canary = "demerase-canary-41c7";
    let c = fix_crew(&w.app, "acme", canary, 1).await;
    let (t, v1) = (c.tenant, c.ids[0]);
    let v2 = successor(&w.app, &c, v1, 1, &format!("{canary} revised"), true).await;
    let v3 = successor(&w.app, &c, v2, 2, &format!("{canary} held"), false).await;
    let mut writer = w.writer().await;
    writer.catch_up().await.expect("drain");
    let lake = w.lake();
    fix(&w.app, c.admin.as_str(), oml_app::types::FixAct::Demote, v2).await;
    writer.catch_up().await.expect("drain the demotion");
    let rows = silver_rows(&lake, &[v1, v2]).await;
    let row = |id: Uuid| {
        rows.iter()
            .find(|r| r.0 == id.to_string())
            .cloned()
            .unwrap_or_else(|| panic!("a silver row of {id}: {rows:?}"))
    };
    assert_eq!(
        row(v1),
        (v1.to_string(), "promoted".to_owned(), true, false),
        "v1 is the tip again, not retracted"
    );
    assert_eq!(
        row(v2),
        (v2.to_string(), "demoted".to_owned(), false, false)
    );

    erase(&w.app, c.admin.as_str(), v1).await;
    writer.catch_up().await.expect("drain the erasure");
    let mut o = w.owner().await;
    let mut tx = o.begin().await.expect("tx");
    sqlx::query("SELECT set_config('oml.tenant_id', $1, true)")
        .bind(t.to_string())
        .execute(&mut *tx)
        .await
        .expect("t");
    let skipped: Vec<String> =
        sqlx::query_scalar("SELECT reason FROM lake_dead_letter WHERE tenant_id = $1")
            .bind(t)
            .fetch_all(&mut *tx)
            .await
            .expect("dead letters");
    assert!(skipped.is_empty(), "nothing skipped: {skipped:?}");
    for id in [v1, v2, v3] {
        let live: Option<bool> = sqlx::query_scalar(
            "SELECT wrapped_dek IS NOT NULL OR destroyed_at IS NULL FROM artifact_keys \
              WHERE tenant_id = $1 AND artifact_id = $2",
        )
        .bind(t)
        .bind(id)
        .fetch_optional(&mut *tx)
        .await
        .expect("key row");
        assert_eq!(live, Some(false), "{id}'s key is destroyed");
    }
    tx.rollback().await.expect("rollback");
    let rows = silver_rows(&lake, &[v1, v2, v3]).await;
    assert_eq!(
        rows.iter()
            .map(|r| (r.0.clone(), r.1.clone(), r.3))
            .collect::<Vec<_>>(),
        {
            let mut want = vec![
                (v1.to_string(), "erased".to_owned(), true),
                (v2.to_string(), "erased".to_owned(), true),
            ];
            want.sort();
            want
        },
        "v1 and v2 erased with no ciphertext; v3, never promoted, has no silver row"
    );
    assert!(files_holding(&lake, canary.as_bytes()).is_empty());
    w.drop().await;
}

async fn sealed(lake: &Lake, id: Uuid) -> Option<Vec<u8>> {
    let batches = oml_lake::query::run(
        lake,
        &format!(
            "SELECT arrow_cast(body_ciphertext, 'Binary') FROM claims WHERE artifact_id = '{id}'"
        ),
    )
    .await
    .expect("query");
    let batch = batches.iter().find(|b| b.num_rows() > 0)?;
    let arr = batch
        .column(0)
        .as_any()
        .downcast_ref::<deltalake::arrow::array::BinaryArray>()?;
    (!arr.is_null(0)).then(|| arr.value(0).to_vec())
}

fn files_holding(lake: &Lake, needle: &[u8]) -> Vec<PathBuf> {
    lake.files()
        .expect("files")
        .into_iter()
        .filter(|f| std::fs::read(f).is_ok_and(|b| b.windows(needle.len()).any(|w| w == needle)))
        .collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn each_tenant_prefix_holds_only_its_own_rows() {
    let Some(w) = World::new("isolation").await else {
        return;
    };
    let (a, _) = tenant(&w.app, "acme", "acme canary", 4).await;
    let (b, _) = tenant(&w.app, "bolt", "bolt canary", 3).await;
    w.writer().await.catch_up().await.expect("drain");
    let lake = w.lake();
    for (mine, theirs) in [(a, b), (b, a)] {
        for spec in [&BRONZE_EVENTS, &SILVER_CLAIMS, &GOLD_LINEAGE] {
            let Some(t) = lake.open(Prefix::Tenant(mine), spec).await.expect("open") else {
                continue;
            };
            let ctx = deltalake::datafusion::prelude::SessionContext::new();
            ctx.register_table("x", t.table_provider().await.expect("provider"))
                .expect("register");
            let rows = ctx
                .sql("SELECT DISTINCT arrow_cast(tenant_id, 'Utf8') FROM x")
                .await
                .expect("sql")
                .collect()
                .await
                .expect("rows");
            let rows: Vec<_> = rows.into_iter().filter(|b| b.num_rows() > 0).collect();
            let ids = rows[0]
                .column(0)
                .as_any()
                .downcast_ref::<deltalake::arrow::array::StringArray>()
                .expect("str");
            assert_eq!(ids.len(), 1);
            assert_eq!(ids.value(0), mine.to_string(), "{} under {mine}", spec.name);
        }
        let prefix = lake.root().join(mine.to_string());
        for f in lake
            .files()
            .expect("files")
            .into_iter()
            .filter(|f| f.starts_with(&prefix))
        {
            let bytes = std::fs::read(&f).expect("file");
            assert!(
                !bytes
                    .windows(36)
                    .any(|w| w == theirs.to_string().as_bytes()),
                "{} names the other tenant",
                f.display()
            );
        }
    }
    w.drop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_crash_between_tables_or_with_an_uncommitted_data_file_replays_to_the_same_lake() {
    let Some(w) = World::new("crash").await else {
        return;
    };
    let (t, ids) = tenant(&w.app, "acme", "crash canary", 6).await;
    let mut writer = w.writer().await;
    writer.catch_up().await.expect("drain");
    let lake = w.lake();
    let events = outbox_rows(&w, t).await;
    // The crash: bronze committed, silver and lineage never did, nor the
    // frontier.
    for spec in [&SILVER_CLAIMS, &GOLD_LINEAGE] {
        std::fs::remove_dir_all(lake.dir(Prefix::Tenant(t), spec)).expect("drop table");
    }
    std::fs::remove_dir_all(lake.dir(Prefix::Provider, &LAKE_BATCHES)).expect("reset");
    // And a data file a crashed commit wrote but never logged.
    let bronze = lake.dir(Prefix::Tenant(t), &BRONZE_EVENTS);
    let data = lake
        .files()
        .expect("files")
        .into_iter()
        .find(|f| f.starts_with(&bronze) && f.extension().is_some_and(|x| x == "parquet"))
        .expect("a bronze data file");
    std::fs::copy(
        &data,
        data.with_file_name("part-00000-orphan-crash.snappy.parquet"),
    )
    .expect("orphan");

    let replay = w.writer().await.catch_up().await.expect("replay");
    let bronze_rows: usize = replay
        .iter()
        .map(|b| b.rows.get(BRONZE_EVENTS.name).copied().unwrap_or(0))
        .sum();
    assert_eq!(bronze_rows, 0, "bronze skips what it holds");
    assert_eq!(count(&lake, "SELECT count(*) FROM events").await, events);
    assert_eq!(
        count(&lake, "SELECT count(*) FROM claims").await,
        ids.len() as i64
    );
    assert_eq!(count(&lake, "SELECT count(*) FROM lineage").await, 2);
    w.drop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn recall_counts_reach_the_lake_without_query_text_for_the_30_days_postgres_keeps() {
    let Some(w) = World::new("telemetry").await else {
        return;
    };
    let (t, ids) = tenant(&w.app, "acme", "telemetry canary", 2).await;
    let mut c = w.owner().await;
    let mut tx = c.begin().await.expect("tx");
    sqlx::query("SELECT set_config('oml.tenant_id', $1, true)")
        .bind(t.to_string())
        .execute(&mut *tx)
        .await
        .expect("t");
    sqlx::query(
        "UPDATE tenants SET telemetry_query_text_since = now() - interval '90 days' WHERE id = $1",
    )
    .bind(t)
    .execute(&mut *tx)
    .await
    .expect("opt in");
    let secret = "opted-in query text 9c1e";
    for (age_days, pipeline, hits) in [
        (0, "bm25", 2),
        (1, "bm25", 0),
        (1, "sparse", 1),
        (45, "bm25", 1),
    ] {
        let hit_ids: Vec<Uuid> = ids.iter().take(hits).copied().collect();
        let scores: Vec<f32> = hit_ids.iter().map(|_| 1.0).collect();
        sqlx::query(
            "INSERT INTO recall_events (tenant_id, recall_id, created_at, key_id, principal, \
             scope_workspace_id, pipeline, access, query_digest, query_text, hit_ids, hit_scores) \
             SELECT $1, gen_random_uuid(), now() - make_interval(days => $2), id, 'p', \
                    (SELECT id FROM workspaces WHERE tenant_id = $1 LIMIT 1), $3, 'postings', \
                    sha256('q'::bytea), $4, $5, $6 FROM api_keys WHERE tenant_id = $1 LIMIT 1",
        )
        .bind(t)
        .bind(age_days)
        .bind(pipeline)
        .bind(secret)
        .bind(&hit_ids)
        .bind(&scores)
        .execute(&mut *tx)
        .await
        .expect("recall event");
    }
    let with_text: i64 =
        sqlx::query_scalar("SELECT count(*) FROM recall_events WHERE query_text IS NOT NULL")
            .fetch_one(&mut *tx)
            .await
            .expect("count");
    assert!(with_text >= 3, "the opt-in kept the text in Postgres");
    tx.commit().await.expect("commit");

    let writer = w.writer().await;
    writer.refresh_telemetry().await.expect("refresh");
    let lake = w.lake();
    assert_eq!(
        count(&lake, "SELECT sum(recalls) FROM recall_daily").await,
        3,
        "the 45-day-old recall is not kept"
    );
    assert_eq!(
        count(&lake, "SELECT sum(empty_recalls) FROM recall_daily").await,
        1
    );
    assert_eq!(
        count(
            &lake,
            "SELECT count(*) FROM recall_daily WHERE pipeline = 'sparse'"
        )
        .await,
        1
    );
    assert!(
        files_holding(&lake, secret.as_bytes()).is_empty(),
        "no lake file holds query text"
    );
    assert!(
        lake.open(Prefix::Tenant(t), &RECALL_DAILY)
            .await
            .expect("open")
            .is_some()
    );
    w.drop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn bench_results_load_once_however_often_they_are_loaded() {
    let dir =
        PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("bench_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let lake = Lake::at(dir.to_str().expect("utf-8")).expect("lake");
    let results = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../eval/bench/results");
    let (files, rows) = load_bench(&lake, std::slice::from_ref(&results))
        .await
        .expect("load");
    assert!(files > 10 && rows > 100, "{files} files, {rows} rows");
    load_bench(&lake, &[results]).await.expect("again");
    assert_eq!(
        count(&lake, "SELECT count(*) FROM bench").await,
        rows as i64
    );
    assert!(
        oml_lake::query::rows(
            &oml_lake::query::run(
                &lake,
                oml_lake::query::named("bench-latest").expect("q").sql
            )
            .await
            .expect("run")
        ) > 0
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn drain_throughput_is_measured() {
    let Some(w) = World::new("throughput").await else {
        return;
    };
    let n = std::env::var("OML_LAKE_THROUGHPUT_N")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(60);
    let started = std::time::Instant::now();
    let (t, _) = tenant(&w.app, "acme", "throughput", n).await;
    let wrote = started.elapsed();
    let events = outbox_rows(&w, t).await;
    let src = Source::connect(&w.lake_url).await.expect("connect");
    let mut writer = Writer::new(src, w.lake(), keyring(), Settings::default());
    let lag = writer.lag_seconds().await.expect("lag");
    let started = std::time::Instant::now();
    writer.catch_up().await.expect("drain");
    let drained = started.elapsed();
    println!(
        "throughput: {events} events ({n} promoted memories) written in {:.1} s; lag before drain {lag} s; drained in {:.2} s = {:.0} events/s",
        wrote.as_secs_f64(),
        drained.as_secs_f64(),
        events as f64 / drained.as_secs_f64()
    );
    assert_eq!(writer.lag_seconds().await.expect("lag"), 0);
    w.drop().await;
}

/// A version's times and its event's, read by the writer as jiff
/// timestamps, equal PostgreSQL's own rendering of the stored values to the
/// microsecond (#445: the writer names no chrono and sqlx decodes no date).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_writers_timestamps_round_trip_postgres_to_the_microsecond() {
    let Some(w) = World::new("timestamps").await else {
        return;
    };
    let (t, ids) = tenant(&w.app, "acme", "timestamp canary", 1).await;
    let src = Source::connect(&w.lake_url).await.expect("connect");
    let m = src
        .memory(t, ids[0])
        .await
        .expect("read")
        .expect("the version");
    let events = src.events(t, 0, i64::MAX).await.expect("events");
    let mut c = w.owner().await;
    let mut tx = c.begin().await.expect("tx");
    sqlx::query("SELECT set_config('oml.tenant_id', $1, true)")
        .bind(t.to_string())
        .execute(&mut *tx)
        .await
        .expect("t");
    let render = "'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"'";
    let (created, promoted): (String, String) = sqlx::query_as(&format!(
        "SELECT to_char(created_at AT TIME ZONE 'UTC', {render}), \
                to_char(promoted_at AT TIME ZONE 'UTC', {render}) \
           FROM memories WHERE tenant_id = $1 AND id = $2"
    ))
    .bind(t)
    .bind(ids[0])
    .fetch_one(&mut *tx)
    .await
    .expect("postgres's rendering");
    let fmt = |ts: jiff::Timestamp| ts.strftime("%Y-%m-%dT%H:%M:%S%.6fZ").to_string();
    assert_eq!(fmt(m.created_at), created);
    assert_eq!(m.promoted_at.map(fmt), Some(promoted));
    assert!(!events.is_empty(), "the tenant's events");
    for e in &events {
        let at: String = sqlx::query_scalar(&format!(
            "SELECT to_char(at AT TIME ZONE 'UTC', {render}) FROM journal \
              WHERE tenant_id = $1 AND seq = $2"
        ))
        .bind(t)
        .bind(e.journal_seq)
        .fetch_one(&mut *tx)
        .await
        .expect("the event's time");
        assert_eq!(fmt(e.at), at, "event {}", e.journal_seq);
    }
    tx.rollback().await.expect("rollback");
    w.drop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_rotated_kek_keeps_every_body_readable_and_an_erased_body_unreadable() {
    let Some(w) = World::new("rotate").await else {
        return;
    };
    let canary = "rotate-canary-5c1d";
    let (t, ids, admin) = tenant_admin(&w.app, "acme", canary, 4).await;
    let path = w.lake_dir.with_extension("kek");
    keyring().write_atomic(&path).expect("kek file");
    let old_id = kek().id().to_owned();
    let mut writer = w.writer_with(Keyring::load(&path).expect("load")).await;
    writer.catch_up().await.expect("drain");
    let lake = w.lake();
    let mut before = Vec::new();
    for id in &ids {
        before.push(sealed(&lake, *id).await.expect("sealed"));
    }
    erase(&w.app, &admin, ids[0]).await;
    writer.catch_up().await.expect("drain the erase");

    // A writer holding the lease is a writer holding the old KEK in memory:
    // rotation refuses until it stops.
    let held = Lease::try_acquire(&w.lake_url)
        .await
        .expect("connect")
        .expect("lease");
    assert!(matches!(
        rotate_kek(&path, &w.lake_url).await,
        Err(RotateError::WriterRunning)
    ));
    held.release().await.expect("release");

    let done = rotate_kek(&path, &w.lake_url).await.expect("rotate");
    assert_eq!(
        done.rewrapped, 3,
        "the three live keys, not the destroyed one"
    );
    assert_eq!(done.retired, vec![old_id.clone()]);
    let ring = Keyring::load(&path).expect("reload");
    assert_eq!(ring.len(), 1, "the old KEK is retired after the re-wrap");
    assert_ne!(ring.current().id(), old_id);
    assert_eq!(ring.current().id(), done.current);

    // Bodies sealed before the rotation open under the new file alone.
    let after = w.writer_with(ring).await;
    for (i, id) in ids.iter().enumerate().skip(1) {
        let opened = after.open_body(t, *id, &before[i]).await.expect("read");
        assert_eq!(
            opened.as_deref(),
            Some(format!("{canary} number {i}").as_bytes()),
            "version {i}"
        );
    }
    // The erased body opens under no key, old or new.
    assert_eq!(
        after.open_body(t, ids[0], &before[0]).await.expect("read"),
        None
    );
    // The retired KEK opens nothing any more.
    let stale = w.writer_with(keyring()).await;
    assert_eq!(
        stale.open_body(t, ids[1], &before[1]).await.expect("read"),
        None
    );
    w.drop().await;
}

#[cfg(unix)]
#[test]
fn a_world_readable_kek_file_stops_the_writer_before_it_connects() {
    use std::os::unix::fs::PermissionsExt as _;
    let path = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("loose-{}.kek", std::process::id()));
    std::fs::write(&path, Kek::generate_hex().expect("hex")).expect("write");
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).expect("chmod");
    let lake = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("loose-{}-lake", std::process::id()));
    for cmd in ["run", "drain-once"] {
        let out = std::process::Command::new(env!("CARGO_BIN_EXE_oml-lakewriter"))
            .args([cmd, "--kek-file"])
            .arg(&path)
            .args([
                "--database-url",
                "postgres://nobody@127.0.0.1:1/none",
                "--lake",
            ])
            .arg(&lake)
            .output()
            .expect("runs");
        assert!(!out.status.success(), "{cmd}");
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(err.contains("owner-only"), "{cmd}: {err}");
    }
}
