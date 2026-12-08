//! The IDENTICAL port-contract suite against the real adapter (workspace-
//! plan.md M1 step 3), plus the adapter-specific laws: concurrent commits to
//! one tenant serialize, the journal refuses UPDATE/DELETE by mechanism
//! (ADR-0002 d4), the fork check verifies the stored head (ADR-0002 d7),
//! grants and denials stay inside their tenant under row-level security, the
//! served-tip index holds one tip per claim, 0005 migrates the PoC's
//! superseded rows to versions and tips and refuses two live first versions
//! of one claim_key (ADR-0025 d10, d18), and 0006's names hold: the
//! `oml_name` domain checks the reference grammar, operator keys share one
//! namespace, the root's `universe` is the tenant's alone, paths derive from
//! names, and a PoC database keeps every row and event (ADR-0026 d1, d2, d6,
//! d7, d11).
//!
//! Each law runs against a throwaway database (`oml_test_<pid>_<n>_<tag>`)
//! owned by the owner of a role pair minted for it alone, migrated by the
//! embedded migrator through the owner login with `oml.serving_role` set,
//! asserted over the serving login, and dropped with its roles best-effort
//! afterwards (ADR-0034 d8). Minting takes a superuser at `DATABASE_URL`; a
//! role that is not one prints `did not run: <role> cannot create roles` and
//! the law returns, except under `OML_TEST_REQUIRE_SPLIT=1`, where it fails.
//! The serving role's privilege laws sit beside the journal guard law, which
//! runs as the owner (ADR-0034 d3, d6), and the role split's boot checks
//! refuse each of their reasons by name and accept a minted, migrated pair
//! (ADR-0034 d5). The status ladder runs end to end through the use cases
//! over the serving login: a proposal and its ratification move the stored
//! status and journal both events under row security, and a child create
//! racing a ratification to `frozen` never leaves a frozen node over
//! an unvalidated child (ADR-0009 d3, d4).

use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use oml_app::App;
use oml_app::domain::access::{Covers, Grant, KeyDenial};
use oml_app::domain::name::{Name, NamedKind};
use oml_app::domain::oauth::ConnectionState;
use oml_app::domain::vocab_edges::EdgeState;
use oml_app::domain::{
    Envelope, EventDraft, EventTime, FrozenOp, KeySet, LadderRefusal, MemoryKind, MemoryStatus,
    Role, Sha256Hash, SignedEnvelope, WorkspaceStatus, event_types, next_envelope, sign,
    verify_chain,
};
use oml_app::doubles::{FixedClock, MarkerScanner, MemSigner, SeqIdGen};
use oml_app::ports::{
    CommitReceipt, CommitRequest, ConnectionStore, JournalStore, MetadataFold, OutboxRow,
    Retriever, StoreError,
};
use oml_app::search::{CandidateScope, MatchMode, OwnHeldScope, RetrievalQuery, RetrieverKind};
use oml_app::types::{
    AppError, BootstrapRequest, ClaimEdgeRecord, KeyRecord, MemoryRecord, PROVIDER_TENANT,
};
use oml_pg::{
    ForkCheckError, MIGRATOR, PgStore, RoleSplitCheckError, RoleSplitError, RoleSplitReason,
    role_split_postflight, role_split_preflight,
};
use oml_port_contracts::{
    ChainRig, KeywordAllReads as _, auth_code_hash, authorization_request, connect_code,
    connect_grant, connector_key, handle_hash, held_memory, key_record, name, pending_transition,
    reject, run_connection_store_suite, run_journal_store_suite, run_retriever_suite,
    test_signing_key, token_pair, workspace_record,
};
use serde_json::{Value, json};
use sqlx::migrate::Migrate as _;
use sqlx::postgres::{PgConnection, PgPool};
use sqlx::{Connection, Executor, Row};
use uuid::Uuid;

fn base_url() -> String {
    // The gate's documented local profile; CI overrides with DATABASE_URL.
    std::env::var("DATABASE_URL")
        .expect("DATABASE_URL names a throwaway PostgreSQL cluster; no suite defaults to one, so none reaches a live server")
}

/// The password of every minted test role; the roles live only as long as
/// their throwaway database.
const PAIR_PASSWORD: &str = "oml_test_pair";

/// `db` at `DATABASE_URL`'s host, logged in as `role`.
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

/// `db` through the owner login of its role pair (ADR-0034 d2, d8).
fn owner_url(db: &str) -> String {
    role_url(db, &format!("{db}_owner"))
}

/// `db` through the serving login of its role pair (ADR-0034 d2, d8).
fn serving_url(db: &str) -> String {
    role_url(db, &format!("{db}_serving"))
}

/// Whether this run can mint the owner/serving role pair every law runs
/// through (ADR-0034 d8). Minting takes a superuser; when `DATABASE_URL`'s
/// role is not one, as the maintainer's local `oml` (CREATEDB alone) is not,
/// this prints `did not run: <role> cannot create roles` and the law
/// returns, and under `OML_TEST_REQUIRE_SPLIT=1`, which CI sets, the same
/// condition fails it, so no run passes vacuously.
async fn splits() -> bool {
    let mut admin = PgConnection::connect(&base_url())
        .await
        .expect("admin connect");
    let (role, mints): (String, bool) = sqlx::query_as(
        "SELECT current_user::text, rolsuper FROM pg_roles WHERE rolname = current_user",
    )
    .fetch_one(&mut admin)
    .await
    .expect("role attributes");
    if mints {
        return true;
    }
    assert!(
        std::env::var("OML_TEST_REQUIRE_SPLIT").as_deref() != Ok("1"),
        "{role} cannot create roles, and OML_TEST_REQUIRE_SPLIT=1 requires the role pair (ADR-0034 d8)"
    );
    println!("did not run: {role} cannot create roles");
    false
}

static DB_N: AtomicU64 = AtomicU64::new(0);

/// Eight hex digits of the clock, so a name a crashed earlier run left
/// behind on the cluster under the same pid and counter is not reused.
fn run_tag() -> String {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock after the epoch")
        .subsec_nanos();
    format!("{nanos:08x}")
}

/// A throwaway database with no migration applied, owned by the owner of a
/// role pair minted for it alone (`<name>_owner`, `<name>_serving`, `LOGIN`
/// and no other attribute; ADR-0034 d2, d8); its name.
async fn fresh_database(created: &Mutex<Vec<String>>) -> String {
    let name = format!(
        "oml_test_{}_{}_{}",
        std::process::id(),
        DB_N.fetch_add(1, Ordering::SeqCst),
        run_tag()
    );
    let mut admin = PgConnection::connect(&base_url())
        .await
        .expect("admin connect");
    for role in ["owner", "serving"] {
        admin
            .execute(format!("CREATE ROLE {name}_{role} LOGIN PASSWORD '{PAIR_PASSWORD}'").as_str())
            .await
            .expect("mint the role pair");
    }
    admin
        .execute(format!("CREATE DATABASE {name} OWNER {name}_owner").as_str())
        .await
        .expect("create throwaway database");
    created.lock().expect("names lock").push(name.clone());
    name
}

/// A store over the serving login of a fresh database, migrated through its
/// owner login with `oml.serving_role` set (ADR-0034 d4, d8).
async fn fresh_store(created: &Mutex<Vec<String>>) -> PgStore {
    let name = fresh_database(created).await;
    let store = PgStore::connect(&serving_url(&name))
        .await
        .expect("connect")
        .with_owner_url(&owner_url(&name));
    store
        .migrate(&owner_url(&name))
        .await
        .expect("embedded migrations apply");
    store
}

// ---------------------------------------------------------------------------
// Seeding a schema before 0047 (ADR-0091 d6)
// ---------------------------------------------------------------------------

/// A full-schema store to seed through the current adapter, and its database
/// name: the rows a schema before 0047 is then seeded with in SQL.
async fn seed_store(created: &Mutex<Vec<String>>) -> (String, PgStore) {
    let name = fresh_database(created).await;
    let store = PgStore::connect(&serving_url(&name))
        .await
        .expect("connect")
        .with_owner_url(&owner_url(&name));
    store
        .migrate(&owner_url(&name))
        .await
        .expect("embedded migrations apply");
    (name, store)
}

/// `db` through `DATABASE_URL`'s own login, which the suites run as a
/// superuser: row security and triggers do not bind it while it copies.
fn superuser_url(db: &str) -> String {
    let base = base_url();
    let (head, _) = base
        .rsplit_once('/')
        .expect("DATABASE_URL names a database");
    format!("{head}/{db}")
}

/// The relation a schema before 0047 names for `table` (ADR-0091 d6).
fn renamed_relation(former: &str) -> String {
    former.replace("workarea", "workspace")
}

/// One row of the current schema in the names and values a schema before
/// 0047 holds: its column names and the stored role, holder, scope, status
/// and act values 0047 rewrites (ADR-0091 d6, d13, d14, d15).
fn row_before_rename(table: &str, row: &Value) -> Value {
    let Value::Object(fields) = row else {
        return row.clone();
    };
    let back = |v: &Value, pairs: &[(&str, &str)]| match v.as_str() {
        Some(s) => pairs
            .iter()
            .find(|(now, _)| *now == s)
            .map_or_else(|| v.clone(), |(_, then)| Value::from(*then)),
        None => v.clone(),
    };
    let statuses = [("protected", "committed"), ("frozen", "validated")];
    fields
        .iter()
        .map(|(key, value)| {
            let column = key
                .replace("workspace", "workarea")
                .replace("used_by", "held_by");
            let value = match (table, column.as_str()) {
                ("workareas", "status") | ("workarea_transitions", "from_status" | "to_status") => {
                    back(value, &statuses)
                }
                // Every schema this seeds predates 0066 too, whose checks
                // hold writer (ADR-0093 d5).
                ("api_keys", "role") => back(
                    value,
                    &[
                        ("reviewer", "dreamer"),
                        ("contributor", "writer"),
                        ("submitter", "writer"),
                    ],
                ),
                ("grants", "role") => {
                    back(value, &[("reviewer", "dreamer"), ("submitter", "writer")])
                }
                ("api_keys" | "memories", "held_by" | "approver_held_by") => {
                    back(value, &[("person", "human")])
                }
                ("api_keys", "guardrail_scope") => back(value, &[("workspace", "workarea")]),
                ("idempotency", "key") => value.as_str().map_or_else(
                    || value.clone(),
                    |k| Value::from(k.replacen(":workspace.", ":workarea.", 1)),
                ),
                _ => value.clone(),
            };
            (column, value)
        })
        .collect::<serde_json::Map<_, _>>()
        .into()
}

/// Seeds `target`, a database at a schema before 0047, in SQL with every row
/// the seed database holds, as that schema names them: each tenant's
/// partitions through `target_store`, then each table the schema has, its
/// columns that schema has, with triggers and foreign keys off for the copy,
/// and every sequence moved past the rows copied. The current adapter writes
/// only the renamed schema, so a law over a migration before 0047 seeds its
/// rows this way (ADR-0091 d6).
async fn seed_before_rename(seed_db: &str, target_db: &str, target_store: &PgStore) {
    let mut seed = PgConnection::connect(&superuser_url(seed_db))
        .await
        .expect("seed connect");
    let tenants: Vec<Uuid> = sqlx::query_scalar("SELECT id FROM tenants ORDER BY id")
        .fetch_all(&mut seed)
        .await
        .expect("tenants");
    for tenant in &tenants {
        target_store
            .create_tenant_partitions(*tenant)
            .await
            .expect("the tenant's partitions at the earlier schema");
    }
    let mut target = PgConnection::connect(&superuser_url(target_db))
        .await
        .expect("target connect");
    target
        .execute("SET session_replication_role = replica")
        .await
        .expect("copy without triggers");
    let tables: Vec<String> = sqlx::query_scalar(
        "SELECT relname::text FROM pg_class \
          WHERE relnamespace = 'public'::regnamespace AND relkind IN ('r', 'p') \
            AND NOT relispartition AND relname <> '_sqlx_migrations' ORDER BY relname",
    )
    .fetch_all(&mut target)
    .await
    .expect("tables");
    for table in tables {
        let source = renamed_relation(&table);
        let exists: bool = sqlx::query_scalar("SELECT to_regclass($1) IS NOT NULL")
            .bind(&source)
            .fetch_one(&mut seed)
            .await
            .expect("source table");
        if !exists {
            continue;
        }
        let rows: Vec<Value> = sqlx::query_scalar(&format!("SELECT to_jsonb(t) FROM {source} t"))
            .fetch_all(&mut seed)
            .await
            .unwrap_or_else(|e| panic!("{source}: {e}"));
        if rows.is_empty() {
            continue;
        }
        let columns: Vec<String> = sqlx::query_scalar(
            "SELECT quote_ident(attname) FROM pg_attribute \
              WHERE attrelid = $1::regclass AND attnum > 0 AND NOT attisdropped \
                AND attgenerated = '' ORDER BY attnum",
        )
        .bind(&table)
        .fetch_all(&mut target)
        .await
        .expect("columns");
        let columns = columns.join(", ");
        let rows: Vec<Value> = rows.iter().map(|r| row_before_rename(&table, r)).collect();
        sqlx::query(&format!(
            "INSERT INTO {table} ({columns}) \
             SELECT {columns} FROM jsonb_populate_recordset(NULL::{table}, $1)"
        ))
        .bind(Value::Array(rows))
        .execute(&mut target)
        .await
        .unwrap_or_else(|e| panic!("{table}: {e}"));
    }
    target
        .execute(
            "DO $seq$ DECLARE r record; BEGIN \
             FOR r IN SELECT c.relname, a.attname, pg_get_serial_sequence(c.relname, a.attname) AS seq \
                        FROM pg_class c JOIN pg_attribute a ON a.attrelid = c.oid \
                       WHERE c.relnamespace = 'public'::regnamespace AND c.relkind IN ('r', 'p') \
                         AND NOT c.relispartition AND a.attnum > 0 AND NOT a.attisdropped LOOP \
               IF r.seq IS NOT NULL THEN \
                 EXECUTE format('SELECT setval(%L, greatest((SELECT max(%I) FROM %I), 1))', \
                                r.seq, r.attname, r.relname); \
               END IF; \
             END LOOP; END $seq$",
        )
        .await
        .expect("sequences past the rows copied");
    target
        .execute("SET session_replication_role = origin")
        .await
        .expect("triggers on");
}

/// A connection to `store`'s database through its owner login, for what
/// only the owner may do: DDL, `ANALYZE`, `_sqlx_migrations`, the journal
/// guard law (ADR-0034 d8).
async fn owner_conn(store: &PgStore) -> PgConnection {
    let db: String = sqlx::query_scalar("SELECT current_database()::text")
        .fetch_one(store.pool())
        .await
        .expect("database name");
    PgConnection::connect(&owner_url(&db))
        .await
        .expect("owner connect")
}

/// Best-effort cleanup; WITH (FORCE) evicts any pool connection still open,
/// and the role pair goes with its database.
async fn drop_dbs(created: &Mutex<Vec<String>>) {
    let names: Vec<String> = created.lock().expect("names lock").drain(..).collect();
    if let Ok(mut admin) = PgConnection::connect(&base_url()).await {
        for name in names {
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
}

// ---------------------------------------------------------------------------
// The identical contract suite
// ---------------------------------------------------------------------------

/// The suite runs on its own thread with a 64 MiB stack: polling its largest
/// laws in a debug build outgrows the 2 MiB a test thread gets, which aborts
/// the whole binary with a stack overflow rather than failing one test.
/// The overflow is the suite's own composition (review finding data-2,
/// checked 2026-12-04: it overflows on 2 MiB): one async function awaits
/// every law of the port in turn, and an unoptimised build gives each
/// awaited law's future its own slot in that function's poll frame, so the
/// frame grows with the number of laws. No served path composes the laws;
/// each store call they make is served one per request, and the lead's
/// request paths run on the 2 MiB test stack in its HTTP suite.
#[test]
fn journal_store_contract_suite() {
    std::thread::Builder::new()
        .name("journal_store_contract_suite".into())
        .stack_size(64 * 1024 * 1024)
        .spawn(|| {
            tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("a runtime for the suite")
                .block_on(async {
                    if !splits().await {
                        return;
                    }
                    let created = Mutex::new(Vec::new());
                    run_journal_store_suite(|| fresh_store(&created)).await;
                    drop_dbs(&created).await;
                });
        })
        .expect("the suite's thread starts")
        .join()
        .expect("the suite passes");
}

/// The double's law over the real store: a legacy row with no stored
/// approval reads, once a fix serves it, approved at the fix's time
/// (ADR-0089 d7; ADR-0077 d6).
#[tokio::test]
async fn a_fix_marks_a_legacy_row_on_postgres_as_on_the_double() {
    if !splits().await {
        return;
    }
    let created = Mutex::new(Vec::new());
    let store = fresh_store(&created).await;
    oml_port_contracts::a_fix_marks_a_legacy_row_with_no_approval_at_the_fixs_time(
        &store,
        |tenant, id| {
            let store = &store;
            async move {
                owner_exec(
                    store,
                    tenant,
                    "UPDATE memories SET approved_at = NULL, approver_used_by = NULL, \
                            approver_same_user = NULL \
                      WHERE tenant_id = $1 AND id = $2",
                    id,
                )
                .await;
            }
        },
    )
    .await;
    drop_dbs(&created).await;
}

/// The unapproved count is of served tips, over the real store: the same
/// law the double passes, so the two agree on a count above zero, and the
/// remedy doctor names brings it to zero (ADR-0077 d6; #311).
#[tokio::test]
async fn the_unapproved_count_is_of_served_tips_and_the_remedy_brings_it_to_zero() {
    if !splits().await {
        return;
    }
    let created = Mutex::new(Vec::new());
    let store = fresh_store(&created).await;
    let db: String = sqlx::query_scalar("SELECT current_database()::text")
        .fetch_one(store.pool())
        .await
        .expect("database name");
    oml_port_contracts::the_unapproved_count_is_of_served_tips_and_a_ratified_successor_brings_it_to_zero(
        &store,
        |tenant, memory| {
            let db = db.clone();
            async move {
                // As migration 0044's fill leaves a version whose verdict it
                // could not match: promoted, its three approval columns null.
                let mut admin = admin_in(&db).await;
                let done = sqlx::query(
                    "UPDATE memories SET approver_used_by = NULL, approver_same_user = NULL, \
                     approved_at = NULL WHERE tenant_id = $1 AND id = $2",
                )
                .bind(tenant)
                .bind(memory)
                .execute(&mut admin)
                .await
                .expect("clear one approval");
                assert_eq!(done.rows_affected(), 1);
                admin.close().await.expect("close");
            }
        },
    )
    .await;
    drop_dbs(&created).await;
}

/// What the recall meter's writer told of lost counts, as the lead's
/// teller logs and counts them.
type Told = std::sync::Arc<Mutex<Vec<(u64, String)>>>;

fn recall_meter(store: &PgStore) -> (std::sync::Arc<oml_pg::recall_meter::PgRecallMeter>, Told) {
    let told: Told = std::sync::Arc::default();
    let heard = std::sync::Arc::clone(&told);
    let (meter, _writer) = oml_pg::recall_meter::PgRecallMeter::spawn(
        store.clone(),
        std::sync::Arc::new(move |count, reason| {
            heard
                .lock()
                .expect("told lock")
                .push((count, reason.to_owned()));
        }),
    );
    (meter, told)
}

/// A graceful stop writes the recall counts the queue still holds before
/// the process ends, and tells of the ones the store refused (ADR-0071 d8).
#[tokio::test]
async fn a_stop_writes_the_recall_counts_still_queued_and_tells_of_the_ones_the_store_refused() {
    use oml_app::ports::RecallMeter as _;
    if !splits().await {
        return;
    }
    let created = Mutex::new(Vec::new());
    let store = fresh_store(&created).await;
    let mut rig = ChainRig::new(591);
    rig.seed_chain(&store, 0).await;
    let account = Uuid::from_u128(0xACC0);
    let at = oml_app::domain::EventTime::parse("2026-11-12T10:00:00.000000Z").expect("a time");
    let (meter, told) = recall_meter(&store);
    for _ in 0..3 {
        meter.count(rig.tenant_id, account, &at);
    }
    // A tenant the store does not hold: its count cannot be written.
    meter.count(Uuid::from_u128(0xDEAD_0000), account, &at);
    assert_eq!(
        meter
            .flush_at_stop(std::time::Duration::from_secs(20))
            .await,
        Ok(())
    );
    // A superuser reads the row past the tenant's row security.
    let db: String = sqlx::query_scalar("SELECT current_database()::text")
        .fetch_one(store.pool())
        .await
        .expect("database name");
    let mut admin = admin_in(&db).await;
    let written: i64 = sqlx::query_scalar(
        "SELECT recalls FROM account_activity WHERE tenant_id = $1 AND user_root = $2",
    )
    .bind(rig.tenant_id)
    .bind(account)
    .fetch_one(&mut admin)
    .await
    .expect("the day's row");
    assert_eq!(written, 3, "the queued counts are written before the stop");
    let told = told.lock().expect("told lock").clone();
    assert_eq!(told.len(), 1, "{told:?}");
    assert_eq!(told[0].0, 1, "the one count the store refused: {told:?}");
    drop_dbs(&created).await;
}

/// A stop that cannot wait for the writer tells how many counts were handed
/// over and not written, and does not hang (ADR-0071 d8).
#[tokio::test]
async fn a_stop_the_writer_does_not_answer_in_time_tells_how_many_counts_it_leaves_unwritten() {
    use oml_app::ports::RecallMeter as _;
    if !splits().await {
        return;
    }
    let created = Mutex::new(Vec::new());
    let store = fresh_store(&created).await;
    let mut rig = ChainRig::new(592);
    rig.seed_chain(&store, 0).await;
    let account = Uuid::from_u128(0xACC1);
    let at = oml_app::domain::EventTime::parse("2026-11-12T10:00:00.000000Z").expect("a time");
    // The day's table is locked, as a long maintenance statement holds it:
    // the writer's statement waits.
    let mut owner = owner_conn(&store).await;
    owner.execute("BEGIN").await.expect("begin");
    owner
        .execute("LOCK TABLE account_activity IN ACCESS EXCLUSIVE MODE")
        .await
        .expect("lock");
    let (meter, told) = recall_meter(&store);
    meter.count(rig.tenant_id, account, &at);
    meter.count(rig.tenant_id, account, &at);
    assert_eq!(
        meter
            .flush_at_stop(std::time::Duration::from_millis(300))
            .await,
        Err(2)
    );
    assert_eq!(
        told.lock().expect("told lock").clone(),
        vec![(
            2,
            "the lead stopped before the writer had written them".to_owned()
        )]
    );
    owner.execute("ROLLBACK").await.expect("release the lock");
    drop_dbs(&created).await;
}

/// Counts told as lost, summed over every telling.
fn told_total(told: &Told) -> u64 {
    told.lock().expect("told lock").iter().map(|(n, _)| n).sum()
}

/// A stop that cannot wait tells every count it accepted and never wrote,
/// the ones the full queue had dropped included: with the writer blocked,
/// what was handed over is what is told as lost (ADR-0071 d8; #333).
#[tokio::test]
async fn a_stop_the_writer_does_not_answer_tells_the_counts_the_full_queue_dropped_too() {
    use oml_app::ports::RecallMeter as _;
    if !splits().await {
        return;
    }
    let created = Mutex::new(Vec::new());
    let store = fresh_store(&created).await;
    let mut rig = ChainRig::new(593);
    rig.seed_chain(&store, 0).await;
    let account = Uuid::from_u128(0xACC2);
    let at = oml_app::domain::EventTime::parse("2026-11-12T10:00:00.000000Z").expect("a time");
    let mut owner = owner_conn(&store).await;
    owner.execute("BEGIN").await.expect("begin");
    owner
        .execute("LOCK TABLE account_activity IN ACCESS EXCLUSIVE MODE")
        .await
        .expect("lock");
    let (meter, told) = recall_meter(&store);
    let handed = oml_pg::recall_meter::QUEUE as u64 + 501;
    for i in 0..handed {
        meter.count(rig.tenant_id, account, &at);
        if i == 0 {
            // The writer takes the first and waits on the lock, so the
            // queue fills behind it.
            tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        }
    }
    assert_eq!(
        meter
            .flush_at_stop(std::time::Duration::from_millis(300))
            .await,
        Err(handed)
    );
    assert_eq!(
        told_total(&told),
        handed,
        "{:?}",
        told.lock().expect("told lock")
    );
    owner.execute("ROLLBACK").await.expect("release the lock");
    // The writer finishing after the stop tells of nothing a second time.
    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    assert_eq!(told_total(&told), handed);
    drop_dbs(&created).await;
}

/// A stop that cannot wait tells every count it accepted and never wrote,
/// the ones the store refused earlier in the pass in flight included: three
/// refused and two held behind a lock are five told, none twice (ADR-0071
/// d8; #333).
#[tokio::test]
async fn a_stop_in_the_middle_of_a_pass_tells_the_counts_the_store_refused_earlier_in_it_too() {
    use oml_app::ports::RecallMeter as _;
    if !splits().await {
        return;
    }
    let created = Mutex::new(Vec::new());
    let store = fresh_store(&created).await;
    let mut rig = ChainRig::new(594);
    rig.seed_chain(&store, 0).await;
    let account = Uuid::from_u128(0xACC3);
    let at = oml_app::domain::EventTime::parse("2026-11-12T10:00:00.000000Z").expect("a time");
    let mut owner = owner_conn(&store).await;
    owner.execute("BEGIN").await.expect("begin");
    owner
        .execute("LOCK TABLE account_activity IN ACCESS EXCLUSIVE MODE")
        .await
        .expect("lock");
    let (meter, told) = recall_meter(&store);
    // A tenant the store does not hold sorts before the real one, so its
    // sum is refused first and the real tenant's waits on the lock.
    for _ in 0..3 {
        meter.count(Uuid::from_u128(1), account, &at);
    }
    for _ in 0..2 {
        meter.count(rig.tenant_id, account, &at);
    }
    // The stop's wait is longer than the pass takes to refuse its first sum.
    assert_eq!(
        meter
            .flush_at_stop(std::time::Duration::from_millis(500))
            .await,
        Err(2),
        "the stop tells of the two it left; the three were told as they were refused"
    );
    assert_eq!(
        told_total(&told),
        5,
        "{:?}",
        told.lock().expect("told lock")
    );
    owner.execute("ROLLBACK").await.expect("release the lock");
    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    assert_eq!(told_total(&told), 5, "nothing is told twice");
    drop_dbs(&created).await;
}

/// A pass that the store refuses several sums of tells one line for them,
/// with the reason's total, not a line per account's day: a store that fails
/// fast would otherwise log about one line per active account per pass
/// (ADR-0071 d8; #342).
#[tokio::test]
async fn a_pass_tells_the_counts_the_store_refused_as_one_line_a_reason() {
    use oml_app::ports::RecallMeter as _;
    if !splits().await {
        return;
    }
    let created = Mutex::new(Vec::new());
    let store = fresh_store(&created).await;
    let account = Uuid::from_u128(0xACC5);
    let at = oml_app::domain::EventTime::parse("2026-11-12T10:00:00.000000Z").expect("a time");
    let (meter, told) = recall_meter(&store);
    // Three tenants the store does not hold: three sums, one reason, handed
    // before the writer's first take so they are one pass.
    for tenant in 1..=3_u128 {
        for _ in 0..2 {
            meter.count(Uuid::from_u128(0xDEAD_0000 + tenant), account, &at);
        }
    }
    assert_eq!(
        meter
            .flush_at_stop(std::time::Duration::from_secs(20))
            .await,
        Ok(())
    );
    let told = told.lock().expect("told lock").clone();
    assert_eq!(told_len_total(&told), 6, "{told:?}");
    assert!(
        told.len() < 3,
        "fewer lines than the three refused sums: {told:?}"
    );
    drop_dbs(&created).await;
}

fn told_len_total(told: &[(u64, String)]) -> u64 {
    told.iter().map(|(n, _)| n).sum()
}

/// The connection laws the double proves, against the real store: the
/// connection folds run inside the commit's transaction under the tenant's
/// `oml.tenant_id`, and a refused fold commits nothing (postgres-schema.md
/// "connections (ADR-0031)"; ADR-0031 d8, d12).
#[tokio::test]
async fn connection_store_contract_suite() {
    if !splits().await {
        return;
    }
    let created = Mutex::new(Vec::new());
    run_connection_store_suite(|| fresh_store(&created)).await;
    drop_dbs(&created).await;
}

/// A fresh store with its search probe run, so the trigram retriever is
/// served wherever 0020 created `pg_trgm` (ADR-0049 d8).
async fn fresh_search_store(created: &Mutex<Vec<String>>) -> PgStore {
    fresh_store(created)
        .await
        .with_search_probe()
        .await
        .expect("search probe")
}

/// The retriever laws the double proves, against the real store, for every
/// retriever it serves: the keyword pair, bm25 and, with `pg_trgm`, trigram
/// (ADR-0049 d7).
#[tokio::test]
async fn retriever_contract_suite() {
    if !splits().await {
        return;
    }
    let created = Mutex::new(Vec::new());
    let probe = fresh_search_store(&created).await;
    assert!(
        probe.retrievers().contains(&RetrieverKind::Trigram),
        "0020 creates pg_trgm as the owner of the database, so the trigram retriever is served"
    );
    run_retriever_suite(|| fresh_search_store(&created)).await;
    drop_dbs(&created).await;
}

/// The learned sparse laws on PostgreSQL, as the serving role under row
/// security (ADR-0052 d15, d16, d17).
#[tokio::test]
async fn sparse_contract_suite() {
    if !splits().await {
        return;
    }
    let created = Mutex::new(Vec::new());
    oml_port_contracts::run_sparse_suite(|| fresh_search_store(&created)).await;
    drop_dbs(&created).await;
}

/// `keyword-all` returns exactly what the v0.5.0 recall returned: the rows
/// and the order of its two statements, merged and cut to `k` as the core
/// merged them, for every query of a fixture (ADR-0049 d7).
#[tokio::test]
async fn keyword_all_returns_exactly_the_v0_5_0_rows_and_order() {
    if !splits().await {
        return;
    }
    let created = Mutex::new(Vec::new());
    let store = fresh_search_store(&created).await;
    let mut rig = ChainRig::new(420);
    rig.seed_chain(&store, 0).await;
    let wa = Uuid::from_u128(0xE2);
    let own = Uuid::from_u128(0xE4);
    let bodies = [
        "deploy the billing service on friday",
        "the billing service owns invoices and billing runs nightly",
        "never deploy on friday evenings, deploy on monday",
        "invoices are numbered per tenant",
        "billing deploy billing deploy",
        "rollback the release with one command",
    ];
    for (i, body) in bodies.iter().enumerate() {
        let m = held_memory(
            rig.tenant_id,
            wa,
            Uuid::from_u128(0x900 + i as u128),
            "rita",
            Uuid::from_u128(0xE5),
            body,
        );
        oml_port_contracts::hold_and_promote(&mut rig, &store, m).await;
    }
    let held = held_memory(
        rig.tenant_id,
        wa,
        Uuid::from_u128(0x950),
        "rita",
        own,
        "billing deploy held",
    );
    oml_port_contracts::hold(&mut rig, &store, held)
        .await
        .expect("hold");
    let kinds = vec!["memory", "derived_fact"];
    for query in [
        "billing",
        "billing deploy",
        "deploy friday",
        "invoices",
        "zebra",
        "the",
    ] {
        for k in [1_usize, 2, 10] {
            let mut tx = store.pool().begin().await.expect("begin");
            sqlx::query("SELECT set_config('oml.tenant_id', $1, true)")
                .bind(rig.tenant_id.to_string())
                .execute(&mut *tx)
                .await
                .expect("tenant");
            let mut old: Vec<(Uuid, f32)> = Vec::new();
            let (fts, held) = (oml_pg::recall_fts_sql(), oml_pg::recall_own_held_sql());
            for row in sqlx::query(&fts)
                .bind(rig.tenant_id)
                .bind(vec![wa])
                .bind(query)
                .bind(&kinds)
                .bind(i64::try_from(k).unwrap())
                .fetch_all(&mut *tx)
                .await
                .expect("v0.5.0 statement")
                .iter()
                .chain(
                    sqlx::query(&held)
                        .bind(rig.tenant_id)
                        .bind(vec![own])
                        .bind(vec![wa])
                        .bind(query)
                        .bind(&kinds)
                        .bind(i64::try_from(k).unwrap())
                        .fetch_all(&mut *tx)
                        .await
                        .expect("v0.5.0 own held statement")
                        .iter(),
                )
            {
                old.push((row.get("id"), row.get("score")));
            }
            tx.commit().await.expect("commit");
            oml_app::domain::budget::hit_order(&mut old, |(id, score)| (*score, *id));
            old.truncate(k);
            let new = store
                .retrieve(
                    rig.tenant_id,
                    RetrieverKind::KeywordAll,
                    &CandidateScope {
                        reference: None,
                        anchor: oml_app::types::AnchorFilter::default(),
                        promoted_nodes: vec![wa],
                        kinds: vec![MemoryKind::Memory, MemoryKind::DerivedFact],
                        instructions: Vec::new(),
                        counted_kinds: vec![MemoryKind::Memory, MemoryKind::DerivedFact],
                        own_held: Some(OwnHeldScope {
                            any_author_nodes: Vec::new(),
                            author_key_ids: vec![own],
                            nodes: vec![wa],
                            current_scanner: None,
                        }),
                        expired_at: None,
                        as_of: None,
                    },
                    RetrievalQuery {
                        query,
                        match_mode: MatchMode::Any,
                        k,
                        sparse: &[],
                        window: None,
                        within: &[],
                    },
                )
                .await
                .expect("keyword-all");
            let new: Vec<(Uuid, f32)> = new
                .candidates
                .iter()
                .map(|c| (c.memory_id, c.score))
                .collect();
            assert_eq!(new, old, "{query:?} k={k}");
        }
    }
    drop_dbs(&created).await;
}

// ---------------------------------------------------------------------------
// Adapter-specific laws
// ---------------------------------------------------------------------------

static EVENT_N: AtomicU64 = AtomicU64::new(1);

/// Builds, signs (test key) and commits one event at an explicit
/// (seq, prev_hash) — what a concurrent writer does after reading the head.
async fn commit_at(
    store: &PgStore,
    tenant_id: Uuid,
    seq: u64,
    prev_hash: Sha256Hash,
    event_type: &str,
) -> Result<CommitReceipt, StoreError> {
    let event_id =
        Uuid::from_u128(0xE000_0000 + u128::from(EVENT_N.fetch_add(1, Ordering::SeqCst)));
    let envelope = Envelope {
        tenant_id,
        seq,
        event_id,
        event_type: event_type.to_owned(),
        prev_hash,
        principal: "race".to_owned(),
        api_key_id: None,
        at: EventTime::parse("2026-10-30T00:00:00.000000Z").expect("fixture time"),
        payload: json!({ "tenant_name": "race" }),
    };
    let event = sign(envelope, &test_signing_key()).expect("signing");
    store
        .commit(CommitRequest {
            event: event.clone(),
            fold: MetadataFold::TenantGenesis { name: name("race") },
            outbox: OutboxRow {
                event_id,
                topic: event.envelope.event_type.clone(),
                payload: json!({ "seq": seq }),
            },
            idempotency: None,
            ceiling: None,
            written: None,
        })
        .await
}

const COMMITS_PER_TASK: u64 = 20;

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_commits_serialize_per_tenant() {
    if !splits().await {
        return;
    }
    let created = Mutex::new(Vec::new());
    let store = Arc::new(fresh_store(&created).await);
    let tenant_id = Uuid::from_u128(0xCAFE);
    commit_at(
        &store,
        tenant_id,
        1,
        Sha256Hash::ZERO,
        event_types::TENANT_GENESIS,
    )
    .await
    .expect("genesis");

    let tasks: Vec<_> = (0..2)
        .map(|_| {
            let store = Arc::clone(&store);
            tokio::spawn(async move {
                let mut done = 0_u64;
                while done < COMMITS_PER_TASK {
                    let head = store
                        .chain_head(tenant_id)
                        .await
                        .expect("head")
                        .expect("head exists after genesis");
                    match commit_at(
                        &store,
                        tenant_id,
                        head.seq + 1,
                        head.hash,
                        event_types::SUBMISSION_REMEMBER,
                    )
                    .await
                    {
                        Ok(_) => done += 1,
                        // The loser of the race re-reads the head and retries:
                        // the advisory lock plus the typed conflict is the
                        // serialization story (ADR-0002 d3).
                        Err(
                            StoreError::SeqConflict { .. } | StoreError::PrevHashConflict { .. },
                        ) => {}
                        Err(e) => panic!("unexpected store error: {e}"),
                    }
                }
            })
        })
        .collect();
    for task in tasks {
        task.await.expect("task");
    }

    let total = 1 + 2 * COMMITS_PER_TASK;
    let events = store
        .events_range(tenant_id, 1, 10_000)
        .await
        .expect("range");
    let seqs: Vec<u64> = events.iter().map(|e| e.envelope.seq).collect();
    assert_eq!(
        seqs,
        (1..=total).collect::<Vec<u64>>(),
        "seq is strictly increasing with no gaps or duplicates"
    );
    let keys = KeySet::new(vec![test_signing_key().verifying_key()]);
    let head = store
        .chain_head(tenant_id)
        .await
        .expect("head")
        .expect("head");
    verify_chain(&events, &keys, Some(&head)).expect("the concurrently written chain verifies");
    drop_dbs(&created).await;
}

/// Signs and commits one `connection.opened` of `connection_id` at an
/// explicit (seq, prev_hash), naming no replaced connection: what a token
/// exchange does after reading the head.
async fn open_at(
    store: &PgStore,
    tenant_id: Uuid,
    head: &oml_app::domain::ChainHead,
    connection_id: Uuid,
) -> Result<CommitReceipt, StoreError> {
    let event_id =
        Uuid::from_u128(0xE000_0000 + u128::from(EVENT_N.fetch_add(1, Ordering::SeqCst)));
    let envelope = Envelope {
        tenant_id,
        seq: head.seq + 1,
        event_id,
        event_type: event_types::CONNECTION_OPENED.to_owned(),
        prev_hash: head.hash,
        principal: "race".to_owned(),
        api_key_id: None,
        // Before the fixture authorization code's expiry, 13:01:00.
        at: EventTime::parse("2026-10-29T13:00:50.000000Z").expect("fixture time"),
        payload: json!({
            "connection_id": connection_id.to_string(),
            "replaces_connection_id": Value::Null,
        }),
    };
    let event = sign(envelope, &test_signing_key()).expect("signing");
    store
        .commit(CommitRequest {
            event: event.clone(),
            fold: MetadataFold::ConnectionOpened {
                connection_id,
                replaces: None,
                auth_code_hash: auth_code_hash(connection_id),
                tokens: token_pair(connection_id),
            },
            outbox: OutboxRow {
                event_id,
                topic: event.envelope.event_type.clone(),
                payload: json!({ "seq": event.envelope.seq }),
            },
            idempotency: None,
            ceiling: None,
            written: None,
        })
        .await
}

/// Two racing `connection.opened` commits for one key leave exactly one
/// open connection: two token exchanges presenting one authorization code
/// each retry past the chain's conflicts, one opens the connection and the
/// other's fold, reading the row under the chain lock, is refused and
/// commits nothing (postgres-schema.md `oauth_connections_open`, redemption
/// is a conditional update; ADR-0031 d7, d10, d12).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn two_racing_connection_opened_commits_for_one_key_leave_exactly_one_open_connection() {
    if !splits().await {
        return;
    }
    let created = Mutex::new(Vec::new());
    let store = Arc::new(fresh_store(&created).await);
    let mut rig = ChainRig::new(330);
    rig.seed_chain(&*store, 0).await;
    let t = rig.tenant_id;
    let key = connector_key(t, Uuid::from_u128(0xD3300));
    rig.issue_key(&*store, key.clone()).await;
    let (code, connection) = (Uuid::from_u128(0xC3301), Uuid::from_u128(0xE3301));
    rig.mint_code(&*store, connect_code(code, key.key_id), None)
        .await
        .expect("mint");
    let spent_at = EventTime::parse("2026-10-29T13:00:20.000000Z").expect("fixture time");
    assert!(store.spend_code(t, code, &spent_at).await.expect("redeem"));
    store
        .authorization_insert(authorization_request(t, key.key_id, code, connection))
        .await
        .expect("request");
    store
        .connection_connect(&handle_hash(connection), connect_grant(connection))
        .await
        .expect("connect");

    let start = Arc::new(tokio::sync::Barrier::new(2));
    let racers: Vec<_> = (0..2)
        .map(|_| {
            let (store, start) = (Arc::clone(&store), Arc::clone(&start));
            tokio::spawn(async move {
                start.wait().await;
                loop {
                    let head = store
                        .chain_head(t)
                        .await
                        .expect("head")
                        .expect("the rig's chain has a head");
                    match open_at(&store, t, &head, connection).await {
                        // The chain's loser re-reads the head and retries,
                        // so the fold is what decides (ADR-0002 d3).
                        Err(
                            StoreError::SeqConflict { .. } | StoreError::PrevHashConflict { .. },
                        ) => {}
                        outcome => return outcome,
                    }
                }
            })
        })
        .collect();
    let mut outcomes = Vec::new();
    for racer in racers {
        outcomes.push(racer.await.expect("racer"));
    }
    let opened: Vec<&CommitReceipt> = outcomes.iter().filter_map(|o| o.as_ref().ok()).collect();
    assert_eq!(opened.len(), 1, "exactly one exchange opens: {outcomes:?}");
    assert!(
        outcomes.iter().any(|o| o.as_ref().err()
            == Some(&StoreError::ConnectionNotOpenable {
                connection_id: connection
            })),
        "the other is refused by the fold, by name: {outcomes:?}"
    );
    assert_eq!(
        store.chain_head(t).await.expect("head").map(|h| h.seq),
        Some(opened[0].seq),
        "the refused opening journals nothing"
    );

    let mut tx = store.pool().begin().await.expect("begin");
    sqlx::query("SELECT set_config('oml.tenant_id', $1, true)")
        .bind(t.to_string())
        .execute(&mut *tx)
        .await
        .expect("tenant");
    let open: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM oauth_connections \
         WHERE tenant_id = $1 AND key_id = $2 AND state = 'open'",
    )
    .bind(t)
    .bind(key.key_id)
    .fetch_one(&mut *tx)
    .await
    .expect("count");
    tx.commit().await.expect("commit");
    assert_eq!(open, 1, "the key has exactly one open connection");
    let row = store
        .connection(t, connection)
        .await
        .expect("read")
        .expect("the row");
    assert_eq!(row.state, ConnectionState::Open);
    assert_eq!(row.opened_seq, Some(opened[0].seq));
    drop(store);
    drop_dbs(&created).await;
}

/// ADR-0002 d4's guard law runs as the owner, the one login privileges let
/// reach the guard trigger (ADR-0034 d8).
#[tokio::test]
async fn journal_refuses_update_and_delete() {
    if !splits().await {
        return;
    }
    let created = Mutex::new(Vec::new());
    let store = fresh_store(&created).await;
    let mut rig = ChainRig::new(90);
    rig.seed_chain(&store, 1).await;

    // ADR-0002 d4: append-only by mechanism — the guard trigger fires even
    // for the table owner inside a correctly tenant-scoped transaction.
    let mut owner = owner_conn(&store).await;
    let mut tx = owner.begin().await.expect("begin");
    sqlx::query("SELECT set_config('oml.tenant_id', $1, true)")
        .bind(rig.tenant_id.to_string())
        .execute(&mut *tx)
        .await
        .expect("set tenant");
    let err = sqlx::query("UPDATE journal SET principal = 'tampered' WHERE tenant_id = $1")
        .bind(rig.tenant_id)
        .execute(&mut *tx)
        .await
        .expect_err("UPDATE on journal is refused");
    assert!(err.to_string().contains("append-only"), "got: {err}");
    drop(tx); // aborted transaction rolls back

    let mut tx = owner.begin().await.expect("begin");
    sqlx::query("SELECT set_config('oml.tenant_id', $1, true)")
        .bind(rig.tenant_id.to_string())
        .execute(&mut *tx)
        .await
        .expect("set tenant");
    let err = sqlx::query("DELETE FROM journal WHERE tenant_id = $1")
        .bind(rig.tenant_id)
        .execute(&mut *tx)
        .await
        .expect_err("DELETE on journal is refused");
    assert!(err.to_string().contains("append-only"), "got: {err}");
    drop(tx);
    drop(owner);
    drop_dbs(&created).await;
}

/// The SQLSTATE a refused statement carried, or a panic naming what was
/// expected to be refused.
fn refused_code(result: Result<sqlx::postgres::PgQueryResult, sqlx::Error>, what: &str) -> String {
    let err = result.expect_err(what);
    err.as_database_error()
        .and_then(|d| d.code())
        .map(|c| c.into_owned())
        .unwrap_or_else(|| panic!("{what}: not a database error: {err}"))
}

/// 0007 grants `journal` SELECT and INSERT alone, so the serving role's
/// UPDATE and DELETE fail on privilege before the guard trigger runs
/// (ADR-0034 d3, d8; ADR-0002 d4).
#[tokio::test]
async fn the_serving_role_is_refused_update_and_delete_on_journal_by_privilege_first() {
    if !splits().await {
        return;
    }
    let created = Mutex::new(Vec::new());
    let store = fresh_store(&created).await;
    let mut rig = ChainRig::new(89);
    rig.seed_chain(&store, 1).await;

    for statement in [
        "UPDATE journal SET principal = 'tampered' WHERE tenant_id = $1",
        "DELETE FROM journal WHERE tenant_id = $1",
    ] {
        let mut tx = store.pool().begin().await.expect("begin");
        sqlx::query("SELECT set_config('oml.tenant_id', $1, true)")
            .bind(rig.tenant_id.to_string())
            .execute(&mut *tx)
            .await
            .expect("set tenant");
        let result = sqlx::query(statement)
            .bind(rig.tenant_id)
            .execute(&mut *tx)
            .await;
        assert_eq!(
            refused_code(result, statement),
            "42501",
            "{statement} is refused by privilege, not by the trigger"
        );
        drop(tx);
    }
    drop_dbs(&created).await;
}

/// The tenants' marker words, one lexeme each under the `simple`
/// configuration `memories_claim_fts` indexes.
const LEXEME_A: &str = "quokkaalpha";
const LEXEME_B: &str = "quokkabravo";

/// `pg_stats` rows of the `public` schema whose text names `needle`, as
/// `conn` reads them with tenant `tenant` set.
async fn stats_naming(conn: &mut PgConnection, tenant: Uuid, needle: &str) -> Vec<String> {
    let mut tx = conn.begin().await.expect("begin");
    sqlx::query("SELECT set_config('oml.tenant_id', $1, true)")
        .bind(tenant.to_string())
        .execute(&mut *tx)
        .await
        .expect("set tenant");
    let rows: Vec<String> = sqlx::query_scalar(
        "SELECT s.tablename::text || '.' || s.attname::text FROM pg_stats s \
         WHERE s.schemaname = 'public' AND strpos(s::text, $1) > 0 ORDER BY 1",
    )
    .bind(needle)
    .fetch_all(&mut *tx)
    .await
    .expect("pg_stats read");
    tx.rollback().await.expect("rollback");
    rows
}

/// FORCE does not filter the owner's `pg_stats` view of the cross-tenant
/// index (spike 3 S3.1); the split keeps that view from the serving role,
/// which sees nothing of tenant B under tenant A, while the owner's view,
/// the control, shows B's lexemes (ADR-0034 d1, d8).
#[tokio::test]
async fn the_serving_role_sees_nothing_of_another_tenant_in_a_tenant_tables_pg_stats_while_the_owners_view_shows_tenant_bs_lexemes()
 {
    if !splits().await {
        return;
    }
    let created = Mutex::new(Vec::new());
    let store = fresh_store(&created).await;
    let mut tenants = Vec::new();
    for (seed, lexeme) in [(87_u64, LEXEME_A), (88, LEXEME_B)] {
        let mut rig = ChainRig::new(seed);
        rig.seed_chain(&store, 0).await;
        let wa = Uuid::from_u128(0xB000 + u128::from(seed));
        rig.create_workspace(
            &store,
            workspace_record(rig.tenant_id, wa, None, "universe"),
        )
        .await;
        for n in 0..4_u128 {
            let memory = held_memory(
                rig.tenant_id,
                wa,
                Uuid::from_u128((u128::from(seed) << 16) | n),
                "stats",
                Uuid::from_u128(0xD000 + u128::from(seed)),
                &format!("{lexeme} runbook step {n}"),
            );
            rig.commit(
                &store,
                event_types::SUBMISSION_REMEMBER,
                json!({ "artifact_id": memory.memory_id.to_string() }),
                MetadataFold::MemoryHeld {
                    imported: None,
                    memory,
                    enqueue: false,
                    findings: Box::default(),
                },
                None,
            )
            .await
            .expect("hold");
        }
        tenants.push(rig.tenant_id);
    }
    let (a, _b) = (tenants[0], tenants[1]);
    let mut owner = owner_conn(&store).await;
    owner.execute("ANALYZE").await.expect("the owner analyses");

    let mut serving = store.pool().acquire().await.expect("serving connection");
    assert_eq!(
        stats_naming(&mut serving, a, LEXEME_B).await,
        Vec::<String>::new(),
        "the serving role, set to tenant A, sees no pg_stats row naming tenant B"
    );
    drop(serving);
    let shown = stats_naming(&mut owner, a, LEXEME_B).await;
    assert!(
        !shown.is_empty(),
        "control: the owner, set to tenant A, reads tenant B's lexemes in pg_stats"
    );
    drop(owner);
    drop_dbs(&created).await;
}

/// The serving role owns nothing and creates nothing, and a table whose
/// migration grants it nothing refuses it: each of these fails on
/// privilege (ADR-0034 d2, d3, d8).
#[tokio::test]
async fn the_serving_role_cannot_alter_drop_or_create_a_table_lift_force_truncate_a_table_or_select_or_insert_on_a_table_whose_migration_grants_nothing()
 {
    if !splits().await {
        return;
    }
    let created = Mutex::new(Vec::new());
    let store = fresh_store(&created).await;
    let mut owner = owner_conn(&store).await;
    owner
        .execute("CREATE TABLE ungranted (id int)")
        .await
        .expect("the owner creates a table no migration grants");
    drop(owner);

    for statement in [
        "ALTER TABLE memories ADD COLUMN intruder int",
        "DROP TABLE memories",
        "CREATE TABLE intruder (id int)",
        "ALTER TABLE memories NO FORCE ROW LEVEL SECURITY",
        "TRUNCATE review_queue",
        "TRUNCATE memories",
        "SELECT * FROM ungranted",
        "INSERT INTO ungranted (id) VALUES (1)",
    ] {
        let result = sqlx::query(statement).execute(store.pool()).await;
        assert_eq!(
            refused_code(result, statement),
            "42501",
            "the serving role is refused {statement}"
        );
    }
    drop_dbs(&created).await;
}

/// `_sqlx_migrations` is the one table without row-level security, and its
/// fence is privilege: 0007 revokes every privilege on it from PUBLIC and
/// grants the serving role none (ADR-0034 d6).
#[tokio::test]
async fn the_serving_role_holds_no_privilege_on_sqlx_migrations() {
    if !splits().await {
        return;
    }
    let created = Mutex::new(Vec::new());
    let store = fresh_store(&created).await;
    let held: Vec<String> = sqlx::query_scalar(
        "SELECT p FROM unnest(ARRAY['SELECT', 'INSERT', 'UPDATE', 'DELETE', 'TRUNCATE', \
         'REFERENCES', 'TRIGGER', 'MAINTAIN']) AS p \
         WHERE has_table_privilege(current_user, '_sqlx_migrations', p)",
    )
    .fetch_all(store.pool())
    .await
    .expect("privilege read");
    assert_eq!(
        held,
        Vec::<String>::new(),
        "no privilege on _sqlx_migrations"
    );
    let result = sqlx::query("SELECT version FROM _sqlx_migrations")
        .execute(store.pool())
        .await;
    assert_eq!(
        refused_code(result, "a serving read of _sqlx_migrations"),
        "42501"
    );
    drop_dbs(&created).await;
}

/// The migration whose grants name `oml.serving_role` fails at
/// `current_setting` (`42704`) on a connection that never set it, and
/// applies once it is set (ADR-0034 d3). It needs no role pair: the
/// connecting role creates the database and is its owner, so this law
/// runs wherever `DATABASE_URL`'s role has CREATEDB.
#[tokio::test]
async fn a_granting_migration_run_without_oml_serving_role_fails_at_current_setting_42704() {
    let name = format!(
        "oml_test_{}_{}_{}",
        std::process::id(),
        DB_N.fetch_add(1, Ordering::SeqCst),
        run_tag()
    );
    let mut admin = PgConnection::connect(&base_url())
        .await
        .expect("admin connect");
    admin
        .execute(format!("CREATE DATABASE {name}").as_str())
        .await
        .expect("create throwaway database");
    let base = base_url();
    let (prefix, _) = base
        .rsplit_once('/')
        .expect("DATABASE_URL names a database path");
    let mut conn = PgConnection::connect(&format!("{prefix}/{name}"))
        .await
        .expect("connect");

    let err = MIGRATOR
        .run(&mut conn)
        .await
        .expect_err("a granting migration without oml.serving_role is refused");
    let refused = match &err {
        sqlx::migrate::MigrateError::ExecuteMigration(e, version) => (
            *version,
            e.as_database_error()
                .and_then(|d| d.code())
                .map(|c| c.into_owned()),
        ),
        other => panic!("not a migration's refusal: {other}"),
    };
    assert_eq!(
        refused,
        (7, Some("42704".to_owned())),
        "0007 fails at current_setting: {err}"
    );

    sqlx::query("SELECT set_config('oml.serving_role', current_user, false)")
        .execute(&mut conn)
        .await
        .expect("set the serving role");
    MIGRATOR
        .run(&mut conn)
        .await
        .expect("control: with oml.serving_role set, the migrations apply");
    drop(conn);
    let _ = admin
        .execute(format!("DROP DATABASE IF EXISTS {name} WITH (FORCE)").as_str())
        .await;
}

// ---------------------------------------------------------------------------
// The role split's boot checks (ADR-0034 d5)
// ---------------------------------------------------------------------------

/// A fresh database's serving store and its owner pool, nothing migrated
/// (ADR-0034 d4, d8); the database's name.
async fn split_pair(created: &Mutex<Vec<String>>) -> (String, PgStore, PgPool) {
    let name = fresh_database(created).await;
    let store = PgStore::connect(&serving_url(&name))
        .await
        .expect("serving connect")
        .with_owner_url(&owner_url(&name));
    let owner = store
        .connect_owner(&owner_url(&name))
        .await
        .expect("owner connect");
    (name, store, owner)
}

/// [`split_pair`], migrated through the owner pool; the pre-migration
/// checks pass on it.
async fn migrated_pair(created: &Mutex<Vec<String>>) -> (String, PgStore, PgPool) {
    let (name, store, owner) = split_pair(created).await;
    role_split_preflight(&owner, store.pool())
        .await
        .expect("control: a minted pair passes the checks before migrating");
    store.migrate_as(&owner).await.expect("migrations apply");
    (name, store, owner)
}

/// A superuser connection to `db`, for what neither role of the pair may do.
async fn admin_in(db: &str) -> PgConnection {
    let base = base_url();
    let (prefix, _) = base
        .rsplit_once('/')
        .expect("DATABASE_URL names a database path");
    PgConnection::connect(&format!("{prefix}/{db}"))
        .await
        .expect("admin connect to the throwaway database")
}

fn refused(result: Result<(), RoleSplitCheckError>, what: &str) -> RoleSplitReason {
    match result {
        Err(RoleSplitCheckError::Refused(RoleSplitError { reason })) => reason,
        Err(other) => panic!("{what}: not a refusal by name: {other}"),
        Ok(()) => panic!("{what}: the check accepted"),
    }
}

/// Both URLs logging in as one role is refused by login, not by URL: two
/// pools over the same login and database are one role (ADR-0034 d5). It
/// needs no role pair, so it runs wherever `DATABASE_URL`'s role has
/// CREATEDB.
#[tokio::test]
async fn preflight_refuses_one_login_for_both_urls_with_same_role() {
    let name = format!(
        "oml_test_{}_{}_{}",
        std::process::id(),
        DB_N.fetch_add(1, Ordering::SeqCst),
        run_tag()
    );
    let mut admin = PgConnection::connect(&base_url())
        .await
        .expect("admin connect");
    admin
        .execute(format!("CREATE DATABASE {name}").as_str())
        .await
        .expect("create throwaway database");
    let base = base_url();
    let (prefix, _) = base
        .rsplit_once('/')
        .expect("DATABASE_URL names a database path");
    let url = format!("{prefix}/{name}");
    let store = PgStore::connect(&url).await.expect("serving connect");
    let owner = store.connect_owner(&url).await.expect("owner connect");

    assert_eq!(
        refused(
            role_split_preflight(&owner, store.pool()).await,
            "one login for both URLs"
        ),
        RoleSplitReason::SameRole
    );
    owner.close().await;
    store.pool().close().await;
    let _ = admin
        .execute(format!("DROP DATABASE IF EXISTS {name} WITH (FORCE)").as_str())
        .await;
}

/// An owner login and a serving login that see two databases are refused
/// (ADR-0034 d5).
#[tokio::test]
async fn preflight_refuses_two_databases_with_different_databases() {
    if !splits().await {
        return;
    }
    let created = Mutex::new(Vec::new());
    let (a, _store, owner) = split_pair(&created).await;
    let b = fresh_database(&created).await;
    let elsewhere = PgStore::connect(&role_url(&b, &format!("{a}_serving")))
        .await
        .expect("the serving login connects to another database");
    assert_eq!(
        refused(
            role_split_preflight(&owner, elsewhere.pool()).await,
            "two databases"
        ),
        RoleSplitReason::DifferentDatabases
    );
    owner.close().await;
    elsewhere.pool().close().await;
    drop_dbs(&created).await;
}

/// A serving role with an attribute d2 refuses, or a member of a role, is
/// refused before migrating (ADR-0034 d2, d5).
#[tokio::test]
async fn preflight_refuses_a_serving_role_with_createdb_or_a_membership_with_serving_role_privileged()
 {
    if !splits().await {
        return;
    }
    let created = Mutex::new(Vec::new());
    let (name, store, owner) = split_pair(&created).await;
    role_split_preflight(&owner, store.pool())
        .await
        .expect("control: the minted pair passes");
    let mut admin = PgConnection::connect(&base_url())
        .await
        .expect("admin connect");
    for (grant, revoke) in [
        (
            format!("ALTER ROLE {name}_serving CREATEDB"),
            format!("ALTER ROLE {name}_serving NOCREATEDB"),
        ),
        (
            format!("GRANT {name}_owner TO {name}_serving"),
            format!("REVOKE {name}_owner FROM {name}_serving"),
        ),
    ] {
        admin.execute(grant.as_str()).await.expect("grant");
        assert_eq!(
            refused(role_split_preflight(&owner, store.pool()).await, &grant),
            RoleSplitReason::ServingRolePrivileged,
            "{grant}"
        );
        admin.execute(revoke.as_str()).await.expect("revoke");
    }
    owner.close().await;
    store.pool().close().await;
    drop_dbs(&created).await;
}

/// A serving role that owns the database, as the one role of every unsplit
/// install does, is refused before migrating (ADR-0034 d5, d7).
#[tokio::test]
async fn preflight_refuses_a_serving_role_that_owns_the_database_as_every_unsplit_install_does_with_serving_role_owns()
 {
    if !splits().await {
        return;
    }
    let created = Mutex::new(Vec::new());
    let (name, store, owner) = split_pair(&created).await;
    let mut admin = PgConnection::connect(&base_url())
        .await
        .expect("admin connect");
    admin
        .execute(format!("ALTER DATABASE {name} OWNER TO {name}_serving").as_str())
        .await
        .expect("the serving role takes the database");
    assert_eq!(
        refused(
            role_split_preflight(&owner, store.pool()).await,
            "the serving role owns the database"
        ),
        RoleSplitReason::ServingRoleOwns
    );
    owner.close().await;
    store.pool().close().await;
    drop_dbs(&created).await;
}

/// A migration that grants `TRUNCATE`, which row security does not bind,
/// is refused after migrating (ADR-0034 d3, d5).
#[tokio::test]
async fn postflight_refuses_a_migration_that_grants_truncate_with_serving_role_privileged() {
    if !splits().await {
        return;
    }
    let created = Mutex::new(Vec::new());
    let (name, store, owner) = migrated_pair(&created).await;
    role_split_postflight(&owner, store.pool())
        .await
        .expect("control: the committed migrations pass");
    sqlx::query(&format!("GRANT TRUNCATE ON memories TO {name}_serving"))
        .execute(&owner)
        .await
        .expect("a migration grants TRUNCATE");
    assert_eq!(
        refused(
            role_split_postflight(&owner, store.pool()).await,
            "TRUNCATE granted"
        ),
        RoleSplitReason::ServingRolePrivileged
    );
    owner.close().await;
    store.pool().close().await;
    drop_dbs(&created).await;
}

/// Any privilege on `_sqlx_migrations`, a grant to `PUBLIC` among them, is
/// refused after migrating (ADR-0034 d5, d6).
#[tokio::test]
async fn postflight_refuses_any_privilege_on_sqlx_migrations_with_serving_role_reads_migrations() {
    if !splits().await {
        return;
    }
    let created = Mutex::new(Vec::new());
    let (name, store, owner) = migrated_pair(&created).await;
    for privilege in [
        "SELECT",
        "INSERT",
        "UPDATE",
        "DELETE",
        "TRUNCATE",
        "REFERENCES",
        "TRIGGER",
        "MAINTAIN",
    ] {
        for grantee in [format!("{name}_serving"), "PUBLIC".to_owned()] {
            sqlx::query(&format!(
                "GRANT {privilege} ON _sqlx_migrations TO {grantee}"
            ))
            .execute(&owner)
            .await
            .expect("grant on _sqlx_migrations");
            assert_eq!(
                refused(
                    role_split_postflight(&owner, store.pool()).await,
                    &format!("{privilege} to {grantee}")
                ),
                RoleSplitReason::ServingRoleReadsMigrations,
                "{privilege} to {grantee}"
            );
            sqlx::query(&format!(
                "REVOKE {privilege} ON _sqlx_migrations FROM {grantee}"
            ))
            .execute(&owner)
            .await
            .expect("revoke on _sqlx_migrations");
        }
    }
    owner.close().await;
    store.pool().close().await;
    drop_dbs(&created).await;
}

/// A serving login the migrations did not grant, as when `postgres.url`
/// names another role, is refused after migrating (ADR-0034 d5): here the
/// migrations granted the owner, the setting naming it.
#[tokio::test]
async fn postflight_refuses_a_serving_login_the_migrations_did_not_grant_with_serving_role_ungranted()
 {
    if !splits().await {
        return;
    }
    let created = Mutex::new(Vec::new());
    let (name, store, owner) = split_pair(&created).await;
    let as_owner = PgStore::connect(&owner_url(&name))
        .await
        .expect("owner store");
    as_owner
        .migrate(&owner_url(&name))
        .await
        .expect("migrations granting the owner apply");
    assert_eq!(
        refused(
            role_split_postflight(&owner, store.pool()).await,
            "an ungranted serving login"
        ),
        RoleSplitReason::ServingRoleUngranted
    );
    as_owner.pool().close().await;
    owner.close().await;
    store.pool().close().await;
    drop_dbs(&created).await;
}

/// A table without `FORCE`, without a policy, or owned by a role other than
/// the owner is refused after migrating (ADR-0034 d1, d5).
#[tokio::test]
async fn postflight_refuses_a_table_without_force_or_a_policy_or_owned_by_another_role_with_table_unfenced()
 {
    if !splits().await {
        return;
    }
    let created = Mutex::new(Vec::new());
    let (name, store, owner) = migrated_pair(&created).await;
    let mut admin = admin_in(&name).await;
    let fenced = "ENABLE ROW LEVEL SECURITY, FORCE ROW LEVEL SECURITY";
    let cases: [(&str, Vec<String>, Vec<String>, bool); 3] = [
        (
            "crews without FORCE",
            vec!["ALTER TABLE crews NO FORCE ROW LEVEL SECURITY".to_owned()],
            vec!["ALTER TABLE crews FORCE ROW LEVEL SECURITY".to_owned()],
            false,
        ),
        (
            "a table with no policy",
            vec![
                "CREATE TABLE unpoliced (id int)".to_owned(),
                format!("ALTER TABLE unpoliced {fenced}"),
            ],
            vec!["DROP TABLE unpoliced".to_owned()],
            false,
        ),
        (
            "a fenced table the superuser owns",
            vec![
                "CREATE TABLE foreign_owned (id int)".to_owned(),
                format!("ALTER TABLE foreign_owned {fenced}"),
                "CREATE POLICY foreign_owned_all ON foreign_owned USING (true)".to_owned(),
            ],
            vec!["DROP TABLE foreign_owned".to_owned()],
            true,
        ),
    ];
    for (what, make, unmake, as_admin) in cases {
        for statement in &make {
            if as_admin {
                admin.execute(statement.as_str()).await.expect(what);
            } else {
                sqlx::query(statement).execute(&owner).await.expect(what);
            }
        }
        assert_eq!(
            refused(role_split_postflight(&owner, store.pool()).await, what),
            RoleSplitReason::TableUnfenced,
            "{what}"
        );
        for statement in &unmake {
            if as_admin {
                admin.execute(statement.as_str()).await.expect(what);
            } else {
                sqlx::query(statement).execute(&owner).await.expect(what);
            }
        }
        role_split_postflight(&owner, store.pool())
            .await
            .unwrap_or_else(|e| panic!("control: undoing {what} passes: {e}"));
    }
    drop(admin);
    owner.close().await;
    store.pool().close().await;
    drop_dbs(&created).await;
}

/// A `SECURITY DEFINER` function in `public`, which would run a serving call
/// as the owner, is refused after migrating (ADR-0034 d5).
#[tokio::test]
async fn postflight_refuses_a_security_definer_function_in_public_with_definer_function() {
    if !splits().await {
        return;
    }
    let created = Mutex::new(Vec::new());
    let (_name, store, owner) = migrated_pair(&created).await;
    sqlx::query(
        "CREATE FUNCTION public.as_owner() RETURNS int LANGUAGE sql SECURITY DEFINER \
         AS 'SELECT 1'",
    )
    .execute(&owner)
    .await
    .expect("the owner creates a definer function");
    assert_eq!(
        refused(
            role_split_postflight(&owner, store.pool()).await,
            "a definer function"
        ),
        RoleSplitReason::DefinerFunction
    );
    owner.close().await;
    store.pool().close().await;
    drop_dbs(&created).await;
}

/// `ltree`'s member objects, which 0006's `CREATE EXTENSION` run by the
/// owner leaves with the bootstrap superuser, are skipped by both checks
/// (ADR-0034 d2, d5): a migrated pair passes before and after migrating.
#[tokio::test]
async fn the_checks_accept_ltrees_extension_members_owned_by_the_bootstrap_superuser() {
    if !splits().await {
        return;
    }
    let created = Mutex::new(Vec::new());
    let (_name, store, owner) = migrated_pair(&created).await;
    let foreign_members: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM pg_depend d \
         JOIN pg_extension e ON e.oid = d.refobjid AND d.refclassid = 'pg_extension'::regclass \
         LEFT JOIN pg_proc p ON d.classid = 'pg_proc'::regclass AND p.oid = d.objid \
         LEFT JOIN pg_type t ON d.classid = 'pg_type'::regclass AND t.oid = d.objid \
         WHERE e.extname = 'ltree' AND d.deptype = 'e' \
           AND coalesce(p.proowner, t.typowner) IS DISTINCT FROM (SELECT oid FROM pg_roles WHERE rolname = current_user) \
           AND coalesce(p.proowner, t.typowner) IS NOT NULL",
    )
    .fetch_one(&owner)
    .await
    .expect("ltree's members");
    assert!(
        foreign_members > 0,
        "precondition: ltree's members are not the owner's"
    );
    role_split_postflight(&owner, store.pool())
        .await
        .expect("the checks after migrating accept ltree's members");
    role_split_preflight(&owner, store.pool())
        .await
        .expect("the checks before migrating accept ltree's members");
    owner.close().await;
    store.pool().close().await;
    drop_dbs(&created).await;
}

/// Rows of `grants` and `key_denials` this session sees with `oml.tenant_id`
/// set to `tenant` (or unset). A role that bypasses row-level security — the
/// superuser CI's service container connects as — reads as
/// `pg_read_all_data` instead, which reads every table and which the
/// policies bind; the local owner role is bound by FORCE as it is.
async fn visible_access_rows(store: &PgStore, tenant: Option<Uuid>) -> (i64, i64) {
    let mut tx = store.pool().begin().await.expect("begin");
    let bypasses: bool =
        sqlx::query("SELECT rolsuper OR rolbypassrls FROM pg_roles WHERE rolname = current_user")
            .fetch_one(&mut *tx)
            .await
            .expect("role attributes")
            .get(0);
    if bypasses {
        sqlx::query("SET LOCAL ROLE pg_read_all_data")
            .execute(&mut *tx)
            .await
            .expect("a role the policies bind");
    }
    if let Some(tenant) = tenant {
        sqlx::query("SELECT set_config('oml.tenant_id', $1, true)")
            .bind(tenant.to_string())
            .execute(&mut *tx)
            .await
            .expect("set tenant");
    }
    let row =
        sqlx::query("SELECT (SELECT count(*) FROM grants), (SELECT count(*) FROM key_denials)")
            .fetch_one(&mut *tx)
            .await
            .expect("counts");
    let counts = (row.get(0), row.get(1));
    tx.rollback().await.expect("rollback");
    counts
}

/// `grants` and `key_denials` carry 0001's FORCE `tenant_isolation`
/// policy: under another tenant's `oml.tenant_id`, or none, neither table
/// shows a row, and `key_access` answers nothing across tenants
/// (postgres-schema.md row-level security; security.md).
#[tokio::test]
async fn grants_of_another_tenant_are_invisible_under_rls() {
    if !splits().await {
        return;
    }
    let created = Mutex::new(Vec::new());
    let store = fresh_store(&created).await;
    let mut a = ChainRig::new(92);
    a.seed_chain(&store, 0).await;
    let node = Uuid::from_u128(0xB92);
    a.create_workspace(
        &store,
        workspace_record(a.tenant_id, node, None, "universe"),
    )
    .await;
    let key = key_record(a.tenant_id, Uuid::from_u128(0xD92), Role::Contributor, None);
    a.issue_key(&store, key.clone()).await;
    a.issue_grant(
        &store,
        key.key_id,
        Grant {
            grant_id: Uuid::from_u128(0xF92),
            node,
            role: Role::Reader,
            deny: Vec::new(),
            covers: Covers::Subtree,
            create: false,
        },
    )
    .await
    .expect("grant");
    a.deny_key(
        &store,
        key.key_id,
        KeyDenial {
            denial_id: Uuid::from_u128(0xF93),
            node,
        },
        key.key_id,
    )
    .await
    .expect("denial");
    let mut b = ChainRig::new(93);
    b.seed_chain(&store, 0).await;

    assert_eq!(
        store.key_access(b.tenant_id, key.key_id).await,
        Ok(None),
        "another tenant's key_access answers nothing"
    );
    let flags: Vec<(String, bool, bool)> = sqlx::query(
        "SELECT relname::text, relrowsecurity, relforcerowsecurity FROM pg_class \
         WHERE relname IN ('grants', 'key_denials') ORDER BY relname",
    )
    .fetch_all(store.pool())
    .await
    .expect("table flags")
    .iter()
    .map(|r| (r.get(0), r.get(1), r.get(2)))
    .collect();
    assert_eq!(
        flags,
        vec![
            ("grants".to_owned(), true, true),
            ("key_denials".to_owned(), true, true),
        ],
        "row-level security is enabled and forced on both tables"
    );
    assert_eq!(
        visible_access_rows(&store, Some(a.tenant_id)).await,
        (1, 1),
        "the owning tenant sees its rows"
    );
    assert_eq!(
        visible_access_rows(&store, Some(b.tenant_id)).await,
        (0, 0),
        "another tenant sees none"
    );
    assert_eq!(
        visible_access_rows(&store, None).await,
        (0, 0),
        "no tenant context sees none"
    );
    drop_dbs(&created).await;
}

#[tokio::test]
async fn fork_check_verifies_and_detects() {
    if !splits().await {
        return;
    }
    let created = Mutex::new(Vec::new());
    let store = fresh_store(&created).await;
    let mut rig = ChainRig::new(91);
    rig.seed_chain(&store, 2).await; // seq 1..=3

    let keys = KeySet::new(vec![test_signing_key().verifying_key()]);
    let head = store
        .verify_stored_chain(rig.tenant_id, &keys)
        .await
        .expect("a clean stored chain verifies");
    assert_eq!(head.seq, 3);

    // Tamper the stored head (the head table carries no append-only
    // trigger); the fork check must now refuse — detection is the backstop
    // (ADR-0002 d7).
    let mut tx = store.pool().begin().await.expect("begin");
    sqlx::query("SELECT set_config('oml.tenant_id', $1, true)")
        .bind(rig.tenant_id.to_string())
        .execute(&mut *tx)
        .await
        .expect("set tenant");
    sqlx::query("UPDATE journal_chain_head SET head_hash = $2 WHERE tenant_id = $1")
        .bind(rig.tenant_id)
        .bind(vec![0_u8; 32])
        .execute(&mut *tx)
        .await
        .expect("tamper the head");
    tx.commit().await.expect("commit tamper");

    let err = store
        .verify_stored_chain(rig.tenant_id, &keys)
        .await
        .expect_err("a forked head is refused");
    assert!(
        matches!(
            err,
            ForkCheckError::Verify(oml_app::domain::VerifyError::HeadMismatch)
        ),
        "got: {err:?}"
    );
    drop_dbs(&created).await;
}

// ---------------------------------------------------------------------------
// Claim versions and tips (migrations/0005_claim_versions.sql)
// ---------------------------------------------------------------------------

/// A throwaway database at the pre-0005 schema, 0001–0004 applied; its name
/// and a connection to it for seeding PoC rows.
async fn poc_schema(created: &Mutex<Vec<String>>) -> (String, PgConnection) {
    schema_through(created, 4).await
}

/// A throwaway database with the migrations up to `version` applied and no
/// later one; its name and a connection to it for seeding rows.
async fn schema_through(created: &Mutex<Vec<String>>, version: i64) -> (String, PgConnection) {
    let name = fresh_database(created).await;
    let mut conn = PgConnection::connect(&owner_url(&name))
        .await
        .expect("connect");
    // 0007 and every later granting migration name the grantee through
    // oml.serving_role, as PgStore::migrate sets it (ADR-0034 d2).
    sqlx::query("SELECT set_config('oml.serving_role', $1, false)")
        .bind(format!("{name}_serving"))
        .execute(&mut conn)
        .await
        .expect("set the serving role");
    conn.ensure_migrations_table()
        .await
        .expect("migrations table");
    for migration in MIGRATOR.iter().filter(|m| m.version <= version) {
        conn.apply(migration)
            .await
            .expect("the earlier migrations apply");
    }
    (name, conn)
}

/// Binds the transaction to `tenant` and stores the tenant row.
async fn poc_tenant(conn: &mut PgConnection, tenant: Uuid) {
    sqlx::query("SELECT set_config('oml.tenant_id', $1, true)")
        .bind(tenant.to_string())
        .execute(&mut *conn)
        .await
        .expect("set tenant");
    sqlx::query("INSERT INTO tenants (id, name) VALUES ($1, 'poc')")
        .bind(tenant)
        .execute(&mut *conn)
        .await
        .expect("tenant");
}

/// One PoC journal row as the pre-0005 schema stores it: the migration reads
/// only its type, payload and `at`, so the hash and signature are filler.
async fn poc_event(
    conn: &mut PgConnection,
    tenant: Uuid,
    seq: i64,
    event_type: &str,
    payload: Value,
    at: &str,
) -> Uuid {
    let event_id = Uuid::from_u128(0xE500_0000 + u128::try_from(seq).expect("seq"));
    sqlx::query(
        "INSERT INTO journal (tenant_id, seq, event_id, event_type, prev_hash, principal, at, \
         payload, signed_bytes, signed_bytes_hash, sig) \
         VALUES ($1, $2, $3, $4, $5, 'poc', ($6)::timestamptz, $7, $8, $9, $10)",
    )
    .bind(tenant)
    .bind(seq)
    .bind(event_id)
    .bind(event_type)
    .bind(vec![0_u8; 32])
    .bind(at)
    .bind(payload)
    .bind(b"{}".to_vec())
    .bind(vec![0_u8; 32])
    .bind(vec![0_u8; 64])
    .execute(&mut *conn)
    .await
    .expect("journal row");
    event_id
}

/// One PoC `memories` row in the pre-0005 shape: a status that may be
/// 'superseded', and `superseded_by` naming the successor.
#[allow(clippy::too_many_arguments, reason = "one column per argument")]
async fn poc_memory(
    conn: &mut PgConnection,
    tenant: Uuid,
    workspace: Uuid,
    id: Uuid,
    claim_key: &str,
    claim: &str,
    status: &str,
    superseded_by: Option<Uuid>,
    created_event_id: Uuid,
    created_at: &str,
) {
    sqlx::query(
        "INSERT INTO memories (id, tenant_id, workarea_id, claim, claim_digest, status, \
         created_event_id, superseded_by, created_at, claim_key, author_principal, \
         author_key_id, lineage_principals, lineage_key_ids) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, ($9)::timestamptz, $10, 'poc/agent', $11, \
         ARRAY['poc/agent'], ARRAY[$11]::uuid[])",
    )
    .bind(id)
    .bind(tenant)
    .bind(workspace)
    .bind(claim)
    .bind(Sha256Hash::digest(claim.as_bytes()).0.to_vec())
    .bind(status)
    .bind(created_event_id)
    .bind(superseded_by)
    .bind(created_at)
    .bind(claim_key)
    .bind(Uuid::from_u128(0xD500))
    .execute(&mut *conn)
    .await
    .expect("memories row");
}

/// The PoC flipped the tip when a supersession was proposed and wrote the
/// replaced version 'superseded' (or, later, promoted with `superseded_by`
/// set). 0005 moves the tip back to where ratification left it: a version
/// whose successor never reached promotion is the served tip again; one
/// whose successor was promoted stays promoted and is history. Versions are
/// numbered per claim_key in capture order, `superseded_by` becomes the
/// successor's `replaces`, and every row gains its kind and NFC byte count
/// (ADR-0025 d6, d10).
#[tokio::test]
async fn a_poc_superseded_row_whose_successor_is_held_migrates_back_to_the_served_tip() {
    if !splits().await {
        return;
    }
    let created = Mutex::new(Vec::new());
    let (name, mut conn) = poc_schema(&created).await;

    let tenant = Uuid::from_u128(0xA500);
    let wa = Uuid::from_u128(0xB500);
    let (quote, quote_next) = (Uuid::from_u128(0xC500), Uuid::from_u128(0xC501));
    let (note, note_next) = (Uuid::from_u128(0xC502), Uuid::from_u128(0xC503));
    // The quote's first version was stored before capture normalized: its
    // byte count is taken from the NFC form.
    let decomposed = "Accra Metals quoted 412 USD/t at the cafe\u{301}";
    let composed = "Accra Metals quoted 412 USD/t at the caf\u{e9}";

    let mut tx = conn.begin().await.expect("begin");
    poc_tenant(&mut tx, tenant).await;
    let promote = |id: Uuid| json!({ "artifact_id": id.to_string() });
    let e1 = poc_event(
        &mut tx,
        tenant,
        1,
        "submission.remember",
        json!({}),
        "2026-10-01T10:00:00Z",
    )
    .await;
    poc_event(
        &mut tx,
        tenant,
        2,
        "lifecycle.promote",
        promote(quote),
        "2026-10-01T10:00:02.5Z",
    )
    .await;
    let e3 = poc_event(
        &mut tx,
        tenant,
        3,
        "lifecycle.supersede",
        json!({}),
        "2026-10-01T10:00:03Z",
    )
    .await;
    let e4 = poc_event(
        &mut tx,
        tenant,
        4,
        "submission.remember",
        json!({}),
        "2026-10-01T10:00:04Z",
    )
    .await;
    poc_event(
        &mut tx,
        tenant,
        5,
        "lifecycle.promote",
        promote(note),
        "2026-10-01T10:00:05Z",
    )
    .await;
    let e6 = poc_event(
        &mut tx,
        tenant,
        6,
        "lifecycle.supersede",
        json!({}),
        "2026-10-01T10:00:06Z",
    )
    .await;
    poc_event(
        &mut tx,
        tenant,
        7,
        "lifecycle.promote",
        promote(note_next),
        "2026-10-01T10:00:07Z",
    )
    .await;
    // A successor is inserted before the version whose superseded_by names
    // it. The quote's successor is still held; it was written 'superseded'
    // by the first PoC. The note's successor was ratified; the later PoC
    // left the replaced version 'promoted' with superseded_by set.
    poc_memory(
        &mut tx,
        tenant,
        wa,
        quote_next,
        "quote",
        "Accra Metals revised to 408 USD/t",
        "held",
        None,
        e3,
        "2026-10-01T10:00:03Z",
    )
    .await;
    poc_memory(
        &mut tx,
        tenant,
        wa,
        quote,
        "quote",
        decomposed,
        "superseded",
        Some(quote_next),
        e1,
        "2026-10-01T10:00:01Z",
    )
    .await;
    poc_memory(
        &mut tx,
        tenant,
        wa,
        note_next,
        "note",
        "the canary note, settled",
        "promoted",
        None,
        e6,
        "2026-10-01T10:00:06Z",
    )
    .await;
    poc_memory(
        &mut tx,
        tenant,
        wa,
        note,
        "note",
        "the canary note",
        "promoted",
        Some(note_next),
        e4,
        "2026-10-01T10:00:04Z",
    )
    .await;
    // A replayable PoC submit receipt, stored before receipts named their
    // version.
    sqlx::query(
        "INSERT INTO idempotency (tenant_id, key, request_digest, response, committed_at) \
         VALUES ($1, 'poc-receipt', $2, $3, now())",
    )
    .bind(tenant)
    .bind(vec![0_u8])
    .bind(json!({
        "memory_id": quote, "claim_key": "quote", "workspace_id": wa, "state": "held",
        "journal_seq": 1, "body_digest": "sha256:00",
    }))
    .execute(&mut *tx)
    .await
    .expect("idempotency row");
    tx.commit().await.expect("commit the PoC rows");
    drop(conn);

    let store = PgStore::connect(&serving_url(&name))
        .await
        .expect("connect")
        .with_owner_url(&owner_url(&name));
    store
        .migrate(&owner_url(&name))
        .await
        .expect("0005 applies over PoC rows");
    let read = |id| {
        let store = store.clone();
        async move {
            store
                .memory(tenant, id)
                .await
                .expect("memory")
                .expect("the row survives the migration")
        }
    };
    let at = |s: &str| Some(EventTime::parse(s).expect("fixed-width time"));

    let q1 = read(quote).await;
    assert_eq!(q1.status, MemoryStatus::Promoted, "no superseded state");
    assert!(q1.is_tip, "its successor never reached promotion");
    assert_eq!((q1.claim_key.as_str(), q1.version), ("quote", 1));
    assert_eq!(q1.replaces, None);
    assert_eq!(q1.promoted_at, at("2026-10-01T10:00:02.500000Z"));
    assert_eq!(
        q1.kind,
        MemoryKind::Memory,
        "the PoC served every row as memory"
    );
    assert_eq!(q1.body_bytes, composed.len() as u64, "the NFC byte count");
    assert_eq!(q1.body, decomposed, "the stored text is not rewritten");
    assert!(!q1.retirement);

    let q2 = read(quote_next).await;
    assert_eq!(q2.status, MemoryStatus::Held);
    assert!(!q2.is_tip);
    assert_eq!(q2.version, 2);
    assert_eq!(q2.replaces, Some(quote));
    assert_eq!(q2.promoted_at, None);

    let n1 = read(note).await;
    assert_eq!(n1.status, MemoryStatus::Promoted);
    assert!(!n1.is_tip, "its successor was ratified");
    assert_eq!(n1.version, 1);
    assert_eq!(n1.promoted_at, at("2026-10-01T10:00:05.000000Z"));
    let n2 = read(note_next).await;
    assert!(n2.is_tip);
    assert_eq!(n2.version, 2);
    assert_eq!(n2.replaces, Some(note));
    assert_eq!(n2.promoted_at, at("2026-10-01T10:00:07.000000Z"));

    // Recall serves each claim's tip and nothing else.
    let hits = store
        .recall_fts(tenant, &[wa], "Accra", &[MemoryKind::Memory], 10)
        .await
        .expect("recall");
    assert_eq!(
        hits.iter().map(|c| c.memory_id).collect::<Vec<_>>(),
        vec![quote]
    );
    let hits = store
        .recall_fts(tenant, &[wa], "canary", &[MemoryKind::Memory], 10)
        .await
        .expect("recall");
    assert_eq!(
        hits.iter().map(|c| c.memory_id).collect::<Vec<_>>(),
        vec![note_next]
    );

    // superseded_by is gone, and the stored receipt names its version.
    let column: Option<String> = sqlx::query_scalar(
        "SELECT column_name::text FROM information_schema.columns \
         WHERE table_name = 'memories' AND column_name = 'superseded_by'",
    )
    .fetch_optional(store.pool())
    .await
    .expect("catalog read");
    assert_eq!(column, None);
    let mut tx = store.pool().begin().await.expect("begin");
    sqlx::query("SELECT set_config('oml.tenant_id', $1, true)")
        .bind(tenant.to_string())
        .execute(&mut *tx)
        .await
        .expect("set tenant");
    let response: Value =
        sqlx::query_scalar("SELECT response FROM idempotency WHERE key = 'poc-receipt'")
            .fetch_one(&mut *tx)
            .await
            .expect("receipt");
    tx.rollback().await.expect("rollback");
    assert_eq!(response["version"], 1, "a PoC submit was a version 1");
    drop_dbs(&created).await;
}

/// The PoC never refused a second claim under a claim_key already in use,
/// so its rows can hold two live first versions of one claim_key in one
/// workspace: a held one beside a promoted one, or two held ones. d18 never
/// lets them stand together, and approving the held one would meet the
/// served tip at promotion as a constraint error, so 0005 refuses them by
/// name and migrates nothing (ADR-0025 d18).
#[tokio::test]
async fn a_poc_held_first_version_beside_a_live_one_refuses_the_migration_by_name() {
    if !splits().await {
        return;
    }
    let created = Mutex::new(Vec::new());
    for first in ["promoted", "held"] {
        let (name, mut conn) = poc_schema(&created).await;
        let tenant = Uuid::from_u128(0xA510);
        let wa = Uuid::from_u128(0xB510);
        let mut tx = conn.begin().await.expect("begin");
        poc_tenant(&mut tx, tenant).await;
        let e1 = poc_event(
            &mut tx,
            tenant,
            1,
            "submission.remember",
            json!({}),
            "2026-10-01T10:00:00Z",
        )
        .await;
        let e2 = poc_event(
            &mut tx,
            tenant,
            2,
            "submission.remember",
            json!({}),
            "2026-10-01T10:00:01Z",
        )
        .await;
        poc_memory(
            &mut tx,
            tenant,
            wa,
            Uuid::from_u128(0xC510),
            "deploy-runbook",
            "roll back before the canary",
            first,
            None,
            e1,
            "2026-10-01T10:00:00Z",
        )
        .await;
        poc_memory(
            &mut tx,
            tenant,
            wa,
            Uuid::from_u128(0xC511),
            "deploy-runbook",
            "drain the canary, then roll back",
            "held",
            None,
            e2,
            "2026-10-01T10:00:01Z",
        )
        .await;
        tx.commit().await.expect("commit the PoC rows");
        drop(conn);

        let store = PgStore::connect(&serving_url(&name))
            .await
            .expect("connect")
            .with_owner_url(&owner_url(&name));
        let err = store
            .migrate(&owner_url(&name))
            .await
            .expect_err("a held first version beside a live one is refused");
        assert!(
            err.to_string()
                .contains("2 live first versions of claim_key deploy-runbook"),
            "beside a {first} first version, got: {err}"
        );
        let applied: Option<i64> =
            sqlx::query_scalar("SELECT version FROM _sqlx_migrations WHERE version = 5")
                .fetch_optional(&mut owner_conn(&store).await)
                .await
                .expect("migration ledger read");
        assert_eq!(applied, None, "0005 migrates nothing it refuses");
    }
    drop_dbs(&created).await;
}

/// A first version rejected without ever being promoted released its
/// claim_key, so the PoC claim captured after it under that key is a fresh
/// version 1 and the served tip, and that claim's successor is 1 + the
/// greatest version before it, whatever its state (audit-and-lineage.md
/// supersession chains; ADR-0025 d10, d18).
#[tokio::test]
async fn a_poc_claim_captured_after_a_rejected_first_version_migrates_as_a_fresh_version_one() {
    if !splits().await {
        return;
    }
    let created = Mutex::new(Vec::new());
    let (name, mut conn) = poc_schema(&created).await;
    let tenant = Uuid::from_u128(0xA520);
    let wa = Uuid::from_u128(0xB520);
    let (rejected, fresh, next) = (
        Uuid::from_u128(0xC520),
        Uuid::from_u128(0xC521),
        Uuid::from_u128(0xC522),
    );
    let mut tx = conn.begin().await.expect("begin");
    poc_tenant(&mut tx, tenant).await;
    let mut events = Vec::new();
    for (seq, at) in [
        "2026-10-01T10:00:00Z",
        "2026-10-01T10:00:01Z",
        "2026-10-01T10:00:02Z",
    ]
    .into_iter()
    .enumerate()
    {
        let seq = i64::try_from(seq).expect("seq") + 1;
        events.push((
            poc_event(&mut tx, tenant, seq, "submission.remember", json!({}), at).await,
            at,
        ));
    }
    // The successor is inserted before the version whose superseded_by
    // names it.
    for (id, claim, status, superseded_by, (event, at)) in [
        (
            rejected,
            "roll back before the canary",
            "rejected",
            None,
            events[0],
        ),
        (
            next,
            "drain the canary within 5 minutes, then roll back",
            "held",
            None,
            events[2],
        ),
        (
            fresh,
            "drain the canary, then roll back",
            "superseded",
            Some(next),
            events[1],
        ),
    ] {
        poc_memory(
            &mut tx,
            tenant,
            wa,
            id,
            "deploy-runbook",
            claim,
            status,
            superseded_by,
            event,
            at,
        )
        .await;
    }
    tx.commit().await.expect("commit the PoC rows");
    drop(conn);

    let store = PgStore::connect(&serving_url(&name))
        .await
        .expect("connect")
        .with_owner_url(&owner_url(&name));
    store
        .migrate(&owner_url(&name))
        .await
        .expect("0005 applies over PoC rows");
    let read = |id| {
        let store = store.clone();
        async move {
            store
                .memory(tenant, id)
                .await
                .expect("memory")
                .expect("the row survives the migration")
        }
    };
    let r = read(rejected).await;
    assert_eq!(
        (r.status, r.version, r.is_tip),
        (MemoryStatus::Rejected, 1, false)
    );
    let f = read(fresh).await;
    assert_eq!(
        (f.status, f.version, f.replaces),
        (MemoryStatus::Promoted, 1, None),
        "the released key starts a fresh version 1"
    );
    assert!(f.is_tip, "its successor never reached promotion");
    let n = read(next).await;
    assert_eq!(
        (n.status, n.version, n.replaces),
        (MemoryStatus::Held, 2, Some(fresh))
    );
    drop_dbs(&created).await;
}

/// The served-tip index is the schema's own refusal: a second promoted tip
/// of one claim_key in one workspace fails at the index whatever wrote it,
/// while a replaced version and another workspace's tip stand beside it;
/// the refusing index is the tenant partition's own, attached to it
/// (postgres-schema.md `memories_served_tip`; ADR-0034 d11).
#[tokio::test]
async fn the_served_tip_index_refuses_a_second_tip() {
    if !splits().await {
        return;
    }
    let created = Mutex::new(Vec::new());
    let store = fresh_store(&created).await;
    let mut rig = ChainRig::new(95);
    rig.seed_chain(&store, 0).await;
    let wa = Uuid::from_u128(0xB95);
    let author = Uuid::from_u128(0xD95);
    let tip = held_memory(
        rig.tenant_id,
        wa,
        Uuid::from_u128(0xC95),
        "wanda",
        author,
        "tip",
    );
    let history = oml_app::types::MemoryRecord {
        memory_id: Uuid::from_u128(0xC96),
        version: 2,
        body: "history".to_owned(),
        ..tip.clone()
    };
    let elsewhere = oml_app::types::MemoryRecord {
        memory_id: Uuid::from_u128(0xC97),
        workspace_id: Uuid::from_u128(0xB96),
        ..tip.clone()
    };
    // Held through the store, then promoted by hand, so that only the
    // index stands between the rows and a second tip.
    for memory in [tip.clone(), history.clone(), elsewhere.clone()] {
        rig.commit(
            &store,
            event_types::SUBMISSION_REMEMBER,
            json!({ "artifact_id": memory.memory_id.to_string() }),
            MetadataFold::MemoryHeld {
                imported: None,
                memory,
                enqueue: false,
                findings: Box::default(),
            },
            None,
        )
        .await
        .expect("hold");
    }
    let mut tx = store.pool().begin().await.expect("begin");
    sqlx::query("SELECT set_config('oml.tenant_id', $1, true)")
        .bind(rig.tenant_id.to_string())
        .execute(&mut *tx)
        .await
        .expect("set tenant");
    let set_tip = "UPDATE memories SET status = 'promoted', is_tip = $2 WHERE id = $1";
    for (id, is_tip) in [
        (tip.memory_id, true),
        (history.memory_id, false),
        (elsewhere.memory_id, true),
    ] {
        sqlx::query(set_tip)
            .bind(id)
            .bind(is_tip)
            .execute(&mut *tx)
            .await
            .expect("a replaced version and another workspace's tip stand");
    }
    let err = sqlx::query(set_tip)
        .bind(history.memory_id)
        .bind(true)
        .execute(&mut *tx)
        .await
        .expect_err("a second tip of one claim is refused");
    let violated = err
        .as_database_error()
        .and_then(|db| db.constraint())
        .unwrap_or_else(|| panic!("a constraint refusal, got: {err}"))
        .to_owned();
    drop(tx);
    // memories is list-partitioned by tenant (0009): the refusing index is
    // the tenant partition's, attached to memories_served_tip.
    let parent: String = sqlx::query_scalar(
        "SELECT i.inhparent::regclass::text FROM pg_inherits i \
          WHERE i.inhrelid = to_regclass($1)",
    )
    .bind(&violated)
    .fetch_one(store.pool())
    .await
    .unwrap_or_else(|e| panic!("{violated} is a partition index: {e}"));
    assert_eq!(parent, "memories_served_tip", "refused by {violated}");
    drop_dbs(&created).await;
}

// ---------------------------------------------------------------------------
// Names (migrations/0006_names.sql)
// ---------------------------------------------------------------------------

/// The `oml_name` domain every named column carries checks the reference
/// grammar: a lowercase RFC 1035 label of 1–63 characters that reads as no
/// id, the derived form admitted, since the fold of the lead's naming writes
/// it (postgres-schema.md names and tenants; ADR-0026 d2).
#[tokio::test]
async fn the_oml_name_domain_admits_the_reference_grammar_and_nothing_else() {
    if !splits().await {
        return;
    }
    let created = Mutex::new(Vec::new());
    let store = fresh_store(&created).await;
    let longest = format!("a{}", "b".repeat(62));
    for value in [
        "universe",
        "metals-crew",
        "q1-2027",
        "a",
        "key-0190f2a47c3e4b1d9a6fe2d8c51b3a07",
        longest.as_str(),
    ] {
        let stored: String = sqlx::query_scalar("SELECT ($1::oml_name)::text")
            .bind(value)
            .fetch_one(store.pool())
            .await
            .unwrap_or_else(|e| panic!("{value:?} is a name: {e}"));
        assert_eq!(stored, value, "stored byte for byte");
    }
    let too_long = format!("a{}", "b".repeat(63));
    for value in [
        "",
        "Zulu",
        "metals_crew",
        "universe.procurement",
        "crew-procure/agent-7",
        "-metals",
        "metals-",
        "2027-q1",
        "étude",
        "0190f2a4-7c3e-4b1d-9a6f-e2d8c51b3a07",
        "abcdef01-2345-6789-abcd-ef0123456789",
        "deadbeefdeadbeefdeadbeefdeadbeef",
        too_long.as_str(),
    ] {
        let err = sqlx::query("SELECT $1::oml_name")
            .bind(value)
            .execute(store.pool())
            .await
            .expect_err("refused, never coerced");
        assert!(err.to_string().contains("oml_name"), "{value:?}: {err}");
    }
    drop_dbs(&created).await;
}

/// Operator keys carry no tenant and share the provider's one namespace:
/// the `api_keys` name index takes their NULL tenant as one value, so a
/// second operator key of a name is refused, while a tenant's key of that
/// name stands beside it and keys with no name never collide
/// (postgres-schema.md `api_keys`; ADR-0026 d1).
#[tokio::test]
async fn two_operator_keys_cannot_share_a_name_though_their_tenant_is_null() {
    if !splits().await {
        return;
    }
    let created = Mutex::new(Vec::new());
    let store = fresh_store(&created).await;
    let mut rig = ChainRig::new(96);
    rig.seed_chain(&store, 0).await;
    let tenant_key = KeyRecord {
        name: Some(name("root-operator")),
        ..key_record(rig.tenant_id, Uuid::from_u128(0xD960), Role::Admin, None)
    };
    rig.issue_key(&store, tenant_key).await;

    // Provider-level rows are the operator path's, which is not built; the
    // owner writes them here by lifting FORCE inside a transaction that
    // rolls back (postgres-schema.md row-level security).
    let mut owner = owner_conn(&store).await;
    let mut tx = owner.begin().await.expect("begin");
    sqlx::query("ALTER TABLE api_keys NO FORCE ROW LEVEL SECURITY")
        .execute(&mut *tx)
        .await
        .expect("the owner lifts FORCE");
    let insert = "INSERT INTO api_keys (id, tenant_id, hash, credential, role, principal, \
                  issued_seq, name) \
                  VALUES ($1, NULL, $2, 'bearer', 'operator', 'provider/operator', 1, $3)";
    for (n, key_name) in [(1_u8, None), (2, None), (3, Some("root-operator"))] {
        sqlx::query(insert)
            .bind(Uuid::from_u128(0xD970 + u128::from(n)))
            .bind(vec![n; 32])
            .bind(key_name)
            .execute(&mut *tx)
            .await
            .expect("unnamed operator keys and a tenant key's name stand together");
    }
    let err = sqlx::query(insert)
        .bind(Uuid::from_u128(0xD974))
        .bind(vec![4_u8; 32])
        .bind(Some("root-operator"))
        .execute(&mut *tx)
        .await
        .expect_err("a second operator key of one name is refused");
    assert!(
        err.to_string().contains("api_keys_tenant_id_name"),
        "got: {err}"
    );
    drop(tx);
    drop_dbs(&created).await;
}

/// The schema itself refuses a non-root workspace named `universe`, whatever
/// wrote it: 0006's CHECK ties `universe` to the root, so the refusal holds
/// under a root that predates names and has no name yet, as every tenant
/// 0006 migrates has, and not only under a root that already holds
/// `universe`. The CHECK passes every unnamed row, so it is laid beside the
/// nullable names. The store answers the creation with `NameTaken`, as
/// errors.md answers a non-root `universe` (postgres-schema.md `workspaces`
/// and "The migration that adds names"; ADR-0026 d5, d6).
#[tokio::test]
async fn the_schema_refuses_a_non_root_workspace_named_universe() {
    if !splits().await {
        return;
    }
    let created = Mutex::new(Vec::new());
    let (db, mut conn) = schema_through(&created, 5).await;
    let (poc, poc_root) = (Uuid::from_u128(0xA960), Uuid::from_u128(0xB960));
    let mut tx = conn.begin().await.expect("begin");
    poc_tenant(&mut tx, poc).await;
    sqlx::query(
        "INSERT INTO workareas (id, tenant_id, parent_id, name, status) \
         VALUES ($1, $2, NULL, 'root', 'committed')",
    )
    .bind(poc_root)
    .bind(poc)
    .execute(&mut *tx)
    .await
    .expect("PoC root");
    tx.commit().await.expect("commit the PoC rows");
    let store = PgStore::connect(&serving_url(&db))
        .await
        .expect("connect")
        .with_owner_url(&owner_url(&db));
    store
        .migrate(&owner_url(&db))
        .await
        .expect("0006 applies over PoC rows");

    let mut rig = ChainRig::new(97);
    rig.seed_chain(&store, 0).await;
    let t = rig.tenant_id;
    let root = Uuid::from_u128(0xB970);
    rig.create_workspace(&store, workspace_record(t, root, None, "universe"))
        .await;

    let impostor = Uuid::from_u128(0xB971);
    let refused = rig
        .commit(
            &store,
            event_types::WORKSPACE_CREATE,
            json!({ "workspace_id": impostor.to_string(), "name": "universe" }),
            MetadataFold::WorkspaceCreated(workspace_record(t, impostor, Some(root), "universe")),
            None,
        )
        .await;
    assert_eq!(
        refused,
        Err(StoreError::NameTaken {
            kind: NamedKind::Workspace,
            name: name("universe"),
        })
    );

    for (tenant, parent, under) in [
        (poc, poc_root, "a root that has no name yet"),
        (t, root, "the root named universe"),
    ] {
        let mut tx = store.pool().begin().await.expect("begin");
        sqlx::query("SELECT set_config('oml.tenant_id', $1, true)")
            .bind(tenant.to_string())
            .execute(&mut *tx)
            .await
            .expect("set tenant");
        let err = sqlx::query(
            "INSERT INTO workspaces (id, tenant_id, parent_id, name, status) \
             VALUES ($1, $2, $3, 'universe', 'development')",
        )
        .bind(impostor)
        .bind(tenant)
        .bind(parent)
        .execute(&mut *tx)
        .await
        .expect_err("the schema refuses a non-root universe");
        assert!(
            err.to_string().contains("workspaces_universe_is_root"),
            "under {under}, got: {err}"
        );
    }
    drop(conn);
    drop_dbs(&created).await;
}

/// A workspace is stored with its `path`, derived at creation from its
/// parent's path and its own name: the `ltree` value of the names from
/// `universe` down (postgres-schema.md `workspaces`; ADR-0026 d7).
#[tokio::test]
async fn a_workspace_is_stored_with_the_path_its_names_derive() {
    if !splits().await {
        return;
    }
    let created = Mutex::new(Vec::new());
    let store = fresh_store(&created).await;
    let mut rig = ChainRig::new(98);
    rig.seed_chain(&store, 0).await;
    let t = rig.tenant_id;
    let (root, procurement, metals) = (
        Uuid::from_u128(0xB980),
        Uuid::from_u128(0xB981),
        Uuid::from_u128(0xB982),
    );
    for w in [
        workspace_record(t, root, None, "universe"),
        workspace_record(t, procurement, Some(root), "procurement"),
        workspace_record(t, metals, Some(procurement), "metals-crew"),
    ] {
        rig.create_workspace(&store, w).await;
    }
    let mut tx = store.pool().begin().await.expect("begin");
    sqlx::query("SELECT set_config('oml.tenant_id', $1, true)")
        .bind(t.to_string())
        .execute(&mut *tx)
        .await
        .expect("set tenant");
    let paths: Vec<(Uuid, String)> =
        sqlx::query_as("SELECT id, path::text FROM workspaces WHERE tenant_id = $1 ORDER BY id")
            .bind(t)
            .fetch_all(&mut *tx)
            .await
            .expect("paths");
    tx.rollback().await.expect("rollback");
    assert_eq!(
        paths,
        vec![
            (root, "universe".to_owned()),
            (procurement, "universe.procurement".to_owned()),
            (metals, "universe.procurement.metals-crew".to_owned()),
        ]
    );
    drop_dbs(&created).await;
}

/// The PoC tables 0006 reaches, besides the journal, in the order a
/// snapshot lists them.
const POC_TABLES: [&str; 10] = [
    "tenants",
    "workspaces",
    "api_keys",
    "journal_chain_head",
    "outbox",
    "memories",
    "review_queue",
    "idempotency",
    "grants",
    "key_denials",
];

/// Every row `tenant`'s row-level security shows of the PoC tables and the
/// journal, one sorted JSON text per row. `renamed` reads the schema after
/// 0006: the columns it adds are left out, and `prior_name` is read under
/// the name the PoC schema gave it, so a row 0006 kept compares equal.
async fn poc_rows(conn: &mut PgConnection, tenant: Uuid, renamed: bool) -> Vec<String> {
    let mut tx = conn.begin().await.expect("begin");
    sqlx::query("SELECT set_config('oml.tenant_id', $1, true)")
        .bind(tenant.to_string())
        .execute(&mut *tx)
        .await
        .expect("set tenant");
    let mut rows = Vec::new();
    for table in POC_TABLES.iter().copied().chain(["journal"]) {
        let row = match (renamed, table) {
            // 0020 adds search_default and 0023 telemetry_query_text_since,
            // null for every tenant they find
            // (ADR-0049 d4); 0040 the federation policy, off with its
            // defaults (ADR-0072 d5); 0054 the export policy, own_root on
            // every existing row (ADR-0084 d10); 0070 sole_admin, true for a
            // tenant whose journal never flagged two admins (ADR-0097 d10).
            (true, "tenants") => {
                "(to_jsonb(t) - 'name' - 'prior_name' - 'crew_id' - 'path' - 'search_default' \
                  - 'telemetry_query_text_since' - 'federation_enabled' \
                  - 'federation_default_sources' - 'federation_max_sources' \
                  - 'export_policy' - 'sole_admin') \
                 || jsonb_build_object('name', t.prior_name)"
            }
            // Before 0017 a workspace's status is the one every build served,
            // derived from parent_id; v0.1.0 stored every node `development`,
            // and the boot stores the served one before 0017 (upgrades.md
            // "Upgrading from v0.5.1 or earlier").
            (false, "workspaces") => {
                "to_jsonb(t) || jsonb_build_object('status', \
                 CASE WHEN t.parent_id IS NULL THEN 'committed' ELSE 'development' END)"
            }
            // 0014 adds user_root and namespace_root_id, folded as false and
            // null for every workspace it finds (ADR-0044 d12); 0028 adds
            // mode, standard for every workspace it finds (ADR-0030 d14);
            // 0040 accept_federated, true for every workspace it finds
            // (ADR-0072 d5); 0072 public, false, and public_act_id, null,
            // for every workspace it finds (ADR-0098 d10).
            (true, "workspaces") => {
                "(to_jsonb(t) - 'name' - 'prior_name' - 'crew_id' - 'path' - 'user_root' \
                 - 'namespace_root_id' - 'mode' - 'accept_federated' - 'public' \
                 - 'public_act_id') \
                 || jsonb_build_object('name', t.prior_name)"
            }
            // 0012 adds credential, folded as bearer for every key it finds
            // (ADR-0031 d7); 0014 adds user_root_id, null for every key it
            // finds (ADR-0044 d12); 0015 adds session_for, null for every
            // key it finds (ADR-0045 d6); 0016 adds guardrail_scope, folded
            // as ancestors (proposed ADR-0037 d4); 0028 adds profile, null
            // for every key it finds (ADR-0030 d14); 0046 adds expires_at
            // and requests_per_minute, null for every key it finds
            // (ADR-0079); 0050 adds linked_user_id and 0064
            // link_pending_user_id, null for every key they find (ADR-0085
            // d16); 0070 pending_act_id and 0073 the suspension, null for
            // every key they find (ADR-0097 d8, d21, d23); 0075
            // issuer_person, null for every key it finds (#508 N1); 0081
            // binding, tip for every key it finds (ADR-0085 d7); 0098 the
            // re-link in force, null for every key it finds (ADR-0097,
            // amendment of 2026-12-05, S6).
            (true, "api_keys") => {
                "to_jsonb(t) - 'name' - 'crew_id' - 'credential' - 'user_root_id' \
                 - 'session_for' - 'guardrail_scope' - 'profile' - 'expires_at' \
                 - 'requests_per_minute' - 'linked_user_id' - 'link_pending_user_id' - 'pending_act_id' \
                 - 'suspended_cause' - 'suspended_act_id' - 'suspended_at' - 'issuer_person' \
                 - 'binding' - 'relinked_seq' - 'relinked_from' - 'relinked_act_id' \
                 - 'relink_window_from' - 'relink_window_until'"
            }
            // 0014 adds covers, subtree for every grant it finds (ADR-0044
            // d12); 0071 adds may_create, false for every grant it finds
            // (ADR-0097 d31); 0073 revoked_epoch, null for every grant it
            // finds (ADR-0097 d10).
            (true, "grants") => "to_jsonb(t) - 'covers' - 'may_create' - 'revoked_epoch'",
            // 0016 adds a guardrail's severity and rule, null on every other
            // kind (proposed ADR-0037 d10); 0020 adds the stored search
            // lexemes, generated from the claim (ADR-0049 d12); 0025 adds
            // the anchor and the latest source check, null on every row
            // written before it (ADR-0057 d1, d5); 0026 adds valid time, open
            // on every existing row (proposed ADR-0059 d11); 0029 adds the origin
            // kind, null on every row written before it and never backfilled
            // (ADR-0063 d2); 0032 adds the format, the title and the derived
            // search text, text/plain with none on every existing row
            // (ADR-0056 d1, d4); 0044 adds the approval, null on every row
            // never promoted (ADR-0077 d6); 0048 adds a skill's, a document's
            // and a test case's fields, null on every existing row (ADR-0080
            // d1; ADR-0081 d1; ADR-0086 d1); 0055 adds the import provenance,
            // null on every version not imported (ADR-0084 d4); 0058 adds the
            // end a ratified supersession replaced, false and null on every
            // existing row (ADR-0089 d16); 0061 adds the author's person,
            // null for the PoC's agent keys, which act for no person
            // (ADR-0085 d16); 0064 adds the fix mark, null on every existing
            // row (ADR-0089 d7); 0094 adds the decision instant of a
            // rejected or withdrawn version (ADR-0083 d15) and 0095 whether a
            // person's reviewer key approved it (ADR-0080 d16), each read
            // from the journal or null.
            (true, "memories") => {
                "to_jsonb(t) - 'severity' - 'rule' - 'search_vector' - 'search_len' \
                 - 'anchor_repo' - 'anchor_uri' - 'anchor_rev' - 'anchor_path' \
                 - 'anchor_fragment' - 'anchor_hash' - 'anchor_hasher' - 'source_check_rev' \
                 - 'source_check_result' - 'source_check_hash' - 'source_check_path' \
                 - 'source_check_fragment' - 'source_check_at' \
                 - 'valid_from' - 'valid_until' - 'valid_from_us' - 'valid_until_us' \
                 - 'origin_kind' - 'scanned_under' - 'format' - 'title' - 'search_text' - 'search_text_by' \
                 - 'approver_used_by' - 'approver_same_user' - 'approved_at' \
                 - 'skill_name' - 'skill_description' - 'document_title' - 'test_shape' \
                 - 'import_provenance' \
                 - 'valid_until_ratified' - 'valid_until_before' - 'valid_until_before_us' \
                 - 'author_person' \
                 - 'admin_fix_id' - 'admin_fix_confirmed' - 'admin_fix_same_user' \
                 - 'admin_fix_reverted' - 'decided_at' - 'approver_person'"
            }
            (true, "key_denials") => "to_jsonb(t) - 'lifted_epoch'",
            // 0066 makes a writer key a contributor and a writer grant a
            // submitter (ADR-0093 d5), so the PoC's rows are read in the
            // roles it leaves them.
            (false, "api_keys") => {
                "to_jsonb(t) || jsonb_build_object('role', \
                 CASE t.role WHEN 'writer' THEN 'contributor' ELSE t.role END)"
            }
            (false, "grants") => {
                "to_jsonb(t) || jsonb_build_object('role', \
                 CASE t.role WHEN 'writer' THEN 'submitter' ELSE t.role END)"
            }
            _ => "to_jsonb(t)",
        };
        // Row-level security does not bind a superuser, as CI's Postgres role
        // is, so the tenant is also named in the query: either role counts the
        // same rows.
        let owner = if table == "tenants" {
            "id"
        } else {
            "tenant_id"
        };
        // Before 0047 the PoC schema holds the former names; its rows are
        // read in the current ones, as 0047 leaves them (ADR-0091 d6). The
        // journal is signed and keeps its names on both sides.
        let from = match (renamed, table) {
            (false, "workspaces") => "workareas",
            _ => table,
        };
        let sql = format!("SELECT '{table} ' || ({row})::text FROM {from} t WHERE t.{owner} = $1");
        let texts: Vec<String> = sqlx::query_scalar(&sql)
            .bind(tenant)
            .fetch_all(&mut *tx)
            .await
            .unwrap_or_else(|e| panic!("{table}: {e}"));
        if table == "journal" {
            rows.extend(texts);
        } else {
            rows.extend(texts.into_iter().map(|text| {
                let (label, row) = text.split_once(' ').expect("a labelled row");
                let row = if renamed {
                    row.to_owned()
                } else {
                    row.replace("workarea", "workspace")
                        .replace("\"held_by\"", "\"used_by\"")
                        .replace("\"human\"", "\"person\"")
                        .replace("\"dreamer\"", "\"reviewer\"")
                        .replace("\"committed\"", "\"protected\"")
                        .replace("\"validated\"", "\"frozen\"")
                };
                // One key order on both sides: jsonb orders keys by length,
                // and a renamed key changes its length.
                let row: Value = serde_json::from_str(&row).expect("a jsonb row");
                format!("{label} {row}")
            }));
        }
    }
    tx.rollback().await.expect("rollback");
    rows.sort();
    rows
}

/// The PoC's duplicate, ungrammatical and reserved names do not stop 0006:
/// every row of every table survives with every value it held, the PoC's
/// names as `prior_name`, and no row gains a name, since only the lead's
/// first start names rows, in a journalled event (ADR-0026 d11). The
/// journal is untouched and still verifies, and the store serves no
/// workspace that has no name yet (postgres-schema.md names and tenants).
#[tokio::test]
async fn a_migrated_poc_database_keeps_every_row_and_every_journal_event() {
    if !splits().await {
        return;
    }
    let created = Mutex::new(Vec::new());
    let (db, mut conn) = schema_through(&created, 5).await;
    let (tenant, twin) = (Uuid::from_u128(0xA600), Uuid::from_u128(0xA601));
    let id = |n: u128| Uuid::from_u128(0xB600 + n);
    let (root, procurement, team, again, impostor) = (id(0), id(1), id(2), id(3), id(4));
    let (admin, writer) = (Uuid::from_u128(0xD600), Uuid::from_u128(0xD601));
    let memory = Uuid::from_u128(0xC600);
    let created_wa = |w: Uuid, parent: Option<Uuid>, wa_name: &str, crew: Value| {
        json!({
            "workarea_id": w, "parent_id": parent, "name": wa_name,
            "status": if parent.is_none() { "committed" } else { "development" },
            "crew": crew, "prefix": null,
        })
    };
    // The PoC's chain, signed: its root named `root`, a crew object, an
    // ungrammatical name, a duplicate one and a non-root `universe`.
    let drafts = [
        (event_types::TENANT_GENESIS, json!({ "tenant_name": "oml" })),
        (
            "workarea.create",
            created_wa(root, None, "root", Value::Null),
        ),
        (
            "workarea.create",
            created_wa(
                procurement,
                Some(root),
                "procurement",
                json!({ "name": "Procurement Crew" }),
            ),
        ),
        (
            "workarea.create",
            created_wa(team, Some(root), "Procurement Team", Value::Null),
        ),
        (
            "workarea.create",
            created_wa(again, Some(team), "procurement", Value::Null),
        ),
        (
            "workarea.create",
            created_wa(impostor, Some(team), "universe", Value::Null),
        ),
        (
            event_types::KEY_ISSUED,
            json!({ "key_id": admin, "role": "admin", "principal": "oml/admin" }),
        ),
        (
            event_types::KEY_ISSUED,
            json!({ "key_id": writer, "role": "writer", "principal": "crew/agent-7" }),
        ),
        (
            event_types::GRANT_ISSUED,
            json!({ "grant_id": id(10), "key_id": writer, "workarea_node_id": procurement }),
        ),
        (
            event_types::KEY_DENIED,
            json!({ "denial_id": id(11), "key_id": admin, "workarea_node_id": team }),
        ),
        (
            event_types::SUBMISSION_REMEMBER,
            json!({ "artifact_id": memory, "workarea_id": procurement }),
        ),
        (event_types::KEY_REVOKED, json!({ "key_id": writer })),
    ];
    let mut head: Option<SignedEnvelope> = None;
    let mut events = Vec::new();
    for (n, (event_type, payload)) in drafts.into_iter().enumerate() {
        let n = u64::try_from(n).expect("seq");
        let draft = EventDraft {
            tenant_id: tenant,
            event_id: Uuid::from_u128(0xE600 + u128::from(n)),
            event_type: event_type.to_owned(),
            principal: "oml/admin".to_owned(),
            api_key_id: None,
            at: EventTime::parse(&format!("2026-10-01T09:00:{n:02}.000000Z")).expect("time"),
            payload,
        };
        let event = sign(
            next_envelope(head.as_ref(), draft).expect("lawful"),
            &test_signing_key(),
        )
        .expect("signing");
        head = Some(event.clone());
        events.push(event);
    }

    let mut tx = conn.begin().await.expect("begin");
    let set_tenant = "SELECT set_config('oml.tenant_id', $1, true)";
    // A second tenant the PoC gave the same name, with its own `root`.
    sqlx::query(set_tenant)
        .bind(twin.to_string())
        .execute(&mut *tx)
        .await
        .expect("set tenant");
    sqlx::query("INSERT INTO tenants (id, name) VALUES ($1, 'oml')")
        .bind(twin)
        .execute(&mut *tx)
        .await
        .expect("twin tenant");
    // v0.1.0 stored every node `development`, its root included.
    sqlx::query(
        "INSERT INTO workareas (id, tenant_id, parent_id, name, status) \
         VALUES ($1, $2, NULL, 'root', 'development')",
    )
    .bind(id(9))
    .bind(twin)
    .execute(&mut *tx)
    .await
    .expect("twin root");

    sqlx::query(set_tenant)
        .bind(tenant.to_string())
        .execute(&mut *tx)
        .await
        .expect("set tenant");
    sqlx::query("INSERT INTO tenants (id, name) VALUES ($1, 'oml')")
        .bind(tenant)
        .execute(&mut *tx)
        .await
        .expect("tenant");
    for event in &events {
        let env = &event.envelope;
        sqlx::query(
            "INSERT INTO journal (tenant_id, seq, event_id, event_type, prev_hash, principal, \
             api_key_id, at, payload, signed_bytes, signed_bytes_hash, sig) \
             VALUES ($1, $2, $3, $4, $5, $6, NULL, ($7)::timestamptz, $8, $9, $10, $11)",
        )
        .bind(tenant)
        .bind(i64::try_from(env.seq).expect("seq"))
        .bind(env.event_id)
        .bind(&env.event_type)
        .bind(env.prev_hash.0.to_vec())
        .bind(&env.principal)
        .bind(env.at.as_str())
        .bind(&env.payload)
        .bind(&event.signed_bytes)
        .bind(event.hash.0.to_vec())
        .bind(event.sig.to_bytes().to_vec())
        .execute(&mut *tx)
        .await
        .expect("journal row");
        sqlx::query(
            "INSERT INTO outbox (tenant_id, tenant_seq, kind, payload) \
             VALUES ($1, $2, 'bronze-event', $3)",
        )
        .bind(tenant)
        .bind(i64::try_from(env.seq).expect("seq"))
        .bind(json!({ "event_id": env.event_id }))
        .execute(&mut *tx)
        .await
        .expect("outbox row");
    }
    let last = head.expect("the chain has a head");
    sqlx::query("INSERT INTO journal_chain_head (tenant_id, seq, head_hash) VALUES ($1, $2, $3)")
        .bind(tenant)
        .bind(i64::try_from(last.envelope.seq).expect("seq"))
        .bind(last.hash.0.to_vec())
        .execute(&mut *tx)
        .await
        .expect("chain head");
    for (w, parent, wa_name, crew) in [
        (root, None, "root", None),
        (
            procurement,
            Some(root),
            "procurement",
            Some(json!({ "name": "Procurement Crew" })),
        ),
        (team, Some(root), "Procurement Team", None),
        (again, Some(team), "procurement", None),
        (impostor, Some(team), "universe", None),
    ] {
        sqlx::query(
            "INSERT INTO workareas (id, tenant_id, parent_id, name, status, crew) \
             VALUES ($1, $2, $3, $4, $5, $6)",
        )
        .bind(w)
        .bind(tenant)
        .bind(parent)
        .bind(wa_name)
        .bind("development")
        .bind(crew)
        .execute(&mut *tx)
        .await
        .expect("workspace row");
    }
    for (key_id, role, principal, seq) in [
        (admin, "admin", "oml/admin", 7_i64),
        (writer, "writer", "crew/agent-7", 8),
    ] {
        sqlx::query(
            "INSERT INTO api_keys (id, tenant_id, hash, role, principal, held_by, \
             default_workarea_id, issued_seq) VALUES ($1, $2, $3, $4, $5, 'agent', $6, $7)",
        )
        .bind(key_id)
        .bind(tenant)
        .bind(Sha256Hash::digest(key_id.as_bytes()).0.to_vec())
        .bind(role)
        .bind(principal)
        .bind(root)
        .bind(seq)
        .execute(&mut *tx)
        .await
        .expect("key row");
    }
    sqlx::query("UPDATE api_keys SET revoked_at = '2026-10-01T09:00:11Z' WHERE id = $1")
        .bind(writer)
        .execute(&mut *tx)
        .await
        .expect("revocation");
    sqlx::query(
        "INSERT INTO grants (id, tenant_id, key_id, role, workarea_node_id, epoch) \
         VALUES ($1, $2, $3, 'writer', $4, 9)",
    )
    .bind(id(10))
    .bind(tenant)
    .bind(writer)
    .bind(procurement)
    .execute(&mut *tx)
    .await
    .expect("grant row");
    sqlx::query(
        "INSERT INTO key_denials (id, tenant_id, key_id, workarea_node_id, epoch, created_by) \
         VALUES ($1, $2, $3, $4, 10, $3)",
    )
    .bind(id(11))
    .bind(tenant)
    .bind(admin)
    .bind(team)
    .execute(&mut *tx)
    .await
    .expect("denial row");
    sqlx::query(
        "INSERT INTO memories (id, tenant_id, workarea_id, claim, claim_digest, status, \
         created_event_id, claim_key, author_principal, author_key_id, version, kind, \
         body_bytes) VALUES ($1, $2, $3, 'nickel quote', $4, 'held', $5, 'quote', \
         'crew/agent-7', $6, 1, 'memory', 12)",
    )
    .bind(memory)
    .bind(tenant)
    .bind(procurement)
    .bind(Sha256Hash::digest(b"nickel quote").0.to_vec())
    .bind(events[10].envelope.event_id)
    .bind(writer)
    .execute(&mut *tx)
    .await
    .expect("memory row");
    sqlx::query("INSERT INTO review_queue (memory_id, tenant_id) VALUES ($1, $2)")
        .bind(memory)
        .bind(tenant)
        .execute(&mut *tx)
        .await
        .expect("queue row");
    sqlx::query(
        "INSERT INTO idempotency (tenant_id, key, request_digest, response, committed_at) \
         VALUES ($1, 'poc-receipt', $2, $3, now())",
    )
    .bind(tenant)
    .bind(vec![0_u8])
    .bind(json!({ "memory_id": memory, "version": 1 }))
    .execute(&mut *tx)
    .await
    .expect("idempotency row");
    tx.commit().await.expect("commit the PoC rows");

    let before = [
        poc_rows(&mut conn, tenant, false).await,
        poc_rows(&mut conn, twin, false).await,
    ];
    for t in [tenant, twin] {
        let mut tx = conn.begin().await.expect("begin");
        sqlx::query(set_tenant)
            .bind(t.to_string())
            .execute(&mut *tx)
            .await
            .expect("set tenant");
        let stored: String =
            sqlx::query_scalar("SELECT status FROM workareas WHERE parent_id IS NULL")
                .fetch_one(&mut *tx)
                .await
                .expect("the PoC root");
        tx.rollback().await.expect("rollback");
        assert_eq!(stored, "development", "the PoC stored its root development");
    }
    let store = PgStore::connect(&serving_url(&db))
        .await
        .expect("connect")
        .with_owner_url(&owner_url(&db));
    store
        .migrate(&owner_url(&db))
        .await
        .expect("0006 applies over the PoC's names");
    let after = [
        poc_rows(&mut conn, tenant, true).await,
        poc_rows(&mut conn, twin, true).await,
    ];
    assert_eq!(
        after, before,
        "every row keeps every value, the PoC's names as prior_name"
    );
    assert_eq!(before[0].len(), 2 * events.len() + 14, "the seeded rows");

    for t in [tenant, twin] {
        let mut tx = conn.begin().await.expect("begin");
        sqlx::query(set_tenant)
            .bind(t.to_string())
            .execute(&mut *tx)
            .await
            .expect("set tenant");
        let named: i64 = sqlx::query_scalar(
            "SELECT (SELECT count(*) FROM tenants WHERE name IS NOT NULL) \
             + (SELECT count(*) FROM workspaces \
                WHERE name IS NOT NULL OR crew_id IS NOT NULL OR path IS NOT NULL) \
             + (SELECT count(*) FROM api_keys WHERE name IS NOT NULL OR crew_id IS NOT NULL) \
             + (SELECT count(*) FROM crews) \
             + (SELECT count(*) FROM key_denials WHERE lifted_epoch IS NOT NULL)",
        )
        .fetch_one(&mut *tx)
        .await
        .expect("named rows");
        tx.rollback().await.expect("rollback");
        assert_eq!(
            named, 0,
            "the migration names nothing, makes no crew and lifts no denial"
        );
    }

    let keys = KeySet::new(vec![test_signing_key().verifying_key()]);
    let verified = store
        .verify_stored_chain(tenant, &keys)
        .await
        .expect("the journal verifies as signed");
    assert_eq!(verified.seq, last.envelope.seq);
    assert!(
        matches!(
            store.workspace(tenant, root).await,
            Err(StoreError::Backend(_))
        ),
        "a workspace with no name yet is not served"
    );
    drop(conn);
    drop_dbs(&created).await;
}

/// The store reports, per table, the rows that predate names: after 0006 a
/// PoC tenant row, each of its workspace rows and each of its keys has none,
/// while a tenant created since, with its `universe` root, a workspace and a
/// key issued under its name, reports nothing (ADR-0026 d9, d11; http-api.md
/// "Rows created before names").
#[tokio::test]
async fn rows_that_predate_names_are_reported_per_table_and_rows_created_since_are_not() {
    if !splits().await {
        return;
    }
    let created = Mutex::new(Vec::new());
    let (db, mut conn) = schema_through(&created, 5).await;
    let poc = Uuid::from_u128(0xA700);
    let (poc_root, poc_team) = (Uuid::from_u128(0xB700), Uuid::from_u128(0xB701));
    let mut tx = conn.begin().await.expect("begin");
    poc_tenant(&mut tx, poc).await;
    for (w, parent, poc_name, status) in [
        (poc_root, None, "root", "committed"),
        (poc_team, Some(poc_root), "Procurement Team", "development"),
    ] {
        sqlx::query(
            "INSERT INTO workareas (id, tenant_id, parent_id, name, status) \
             VALUES ($1, $2, $3, $4, $5)",
        )
        .bind(w)
        .bind(poc)
        .bind(parent)
        .bind(poc_name)
        .bind(status)
        .execute(&mut *tx)
        .await
        .expect("PoC workspace");
    }
    sqlx::query(
        "INSERT INTO api_keys (id, tenant_id, hash, role, principal, held_by, issued_seq) \
         VALUES ($1, $2, $3, 'admin', 'oml/admin', 'human', 3)",
    )
    .bind(Uuid::from_u128(0xD700))
    .bind(poc)
    .bind(Sha256Hash::digest(b"poc admin key").0.to_vec())
    .execute(&mut *tx)
    .await
    .expect("PoC key");
    tx.commit().await.expect("commit the PoC rows");
    let store = PgStore::connect(&serving_url(&db))
        .await
        .expect("connect")
        .with_owner_url(&owner_url(&db));
    store
        .migrate(&owner_url(&db))
        .await
        .expect("0006 applies over PoC rows");

    let mut rig = ChainRig::new(97);
    rig.seed_chain(&store, 0).await;
    let t = rig.tenant_id;
    let (root, crew, key) = (
        Uuid::from_u128(0xB970),
        Uuid::from_u128(0xB971),
        Uuid::from_u128(0xD970),
    );
    rig.create_workspace(&store, workspace_record(t, root, None, "universe"))
        .await;
    rig.create_workspace(&store, workspace_record(t, crew, Some(root), "metals-crew"))
        .await;
    rig.issue_key(
        &store,
        KeyRecord {
            name: Some(name("agent-7")),
            ..key_record(t, key, Role::Contributor, None)
        },
    )
    .await;

    assert_eq!(
        store
            .rows_without_names(&[poc, t])
            .await
            .expect("the check reads"),
        vec![("tenants", 1), ("workspaces", 2), ("api_keys", 1)],
        "the PoC tenant, both its workspaces and its key, and nothing created since"
    );
    assert_eq!(
        store
            .rows_without_names(&[t])
            .await
            .expect("the check reads"),
        Vec::<(&str, u64)>::new(),
        "a tenant created since names reports nothing"
    );
    drop(conn);
    drop_dbs(&created).await;
}

/// The lead's naming over a database migration 0006 left: one
/// `system.names_assigned` on the chain, whose fold alone fills the tenant's,
/// each workspace's and each key's name, makes the crew records and points
/// the workspaces at them, and derives every path; the journal still
/// verifies as signed, every workspace is served again, and a second run
/// journals nothing (http-api.md rows created before names; ADR-0026 d11).
#[tokio::test]
async fn the_naming_fills_the_names_crews_and_paths_of_a_migrated_poc_database_once() {
    if !splits().await {
        return;
    }
    let created = Mutex::new(Vec::new());
    let (db, mut conn) = schema_through(&created, 5).await;
    let tenant = Uuid::from_u128(0xA900);
    let id = |n: u128| Uuid::from_u128(0xB900 + n);
    let (root, procurement, team, again) = (id(0), id(1), id(2), id(3));
    let (admin, writer) = (Uuid::from_u128(0xD900), Uuid::from_u128(0xD901));
    let crew = json!({ "name": "Procurement Crew", "external_manager": "crewd.example.com" });
    let created_wa = |w: Uuid, parent: Option<Uuid>, wa_name: &str, crew: &Value| {
        json!({
            "workarea_id": w, "parent_id": parent, "name": wa_name,
            "status": if parent.is_none() { "committed" } else { "development" },
            "crew": crew, "prefix": null,
        })
    };
    let workspaces = [
        (root, None, "root", Value::Null),
        (procurement, Some(root), "procurement", crew.clone()),
        (team, Some(root), "Procurement Team", crew.clone()),
        (again, Some(team), "procurement", Value::Null),
    ];
    let mut drafts = vec![(event_types::TENANT_GENESIS, json!({ "tenant_name": "oml" }))];
    for (w, parent, wa_name, crew) in &workspaces {
        drafts.push(("workarea.create", created_wa(*w, *parent, wa_name, crew)));
    }
    drafts.push((
        event_types::KEY_ISSUED,
        json!({ "key_id": admin, "role": "admin", "principal": "oml/admin" }),
    ));
    drafts.push((
        event_types::KEY_ISSUED,
        json!({ "key_id": writer, "role": "writer", "principal": "crew/agent-7" }),
    ));
    let mut head: Option<SignedEnvelope> = None;
    let mut events = Vec::new();
    for (n, (event_type, payload)) in drafts.into_iter().enumerate() {
        let n = u64::try_from(n).expect("seq");
        let draft = EventDraft {
            tenant_id: tenant,
            event_id: Uuid::from_u128(0xE900 + u128::from(n)),
            event_type: event_type.to_owned(),
            principal: "oml/admin".to_owned(),
            api_key_id: None,
            at: EventTime::parse(&format!("2026-10-01T09:00:{n:02}.000000Z")).expect("time"),
            payload,
        };
        let event = sign(
            next_envelope(head.as_ref(), draft).expect("lawful"),
            &test_signing_key(),
        )
        .expect("signing");
        head = Some(event.clone());
        events.push(event);
    }

    // The rows the PoC folded from that chain, at the pre-0006 schema.
    let mut tx = conn.begin().await.expect("begin");
    poc_tenant(&mut tx, tenant).await;
    for event in &events {
        let env = &event.envelope;
        sqlx::query(
            "INSERT INTO journal (tenant_id, seq, event_id, event_type, prev_hash, principal, \
             api_key_id, at, payload, signed_bytes, signed_bytes_hash, sig) \
             VALUES ($1, $2, $3, $4, $5, $6, NULL, ($7)::timestamptz, $8, $9, $10, $11)",
        )
        .bind(tenant)
        .bind(i64::try_from(env.seq).expect("seq"))
        .bind(env.event_id)
        .bind(&env.event_type)
        .bind(env.prev_hash.0.to_vec())
        .bind(&env.principal)
        .bind(env.at.as_str())
        .bind(&env.payload)
        .bind(&event.signed_bytes)
        .bind(event.hash.0.to_vec())
        .bind(event.sig.to_bytes().to_vec())
        .execute(&mut *tx)
        .await
        .expect("journal row");
    }
    let last = head.expect("the chain has a head");
    sqlx::query("INSERT INTO journal_chain_head (tenant_id, seq, head_hash) VALUES ($1, $2, $3)")
        .bind(tenant)
        .bind(i64::try_from(last.envelope.seq).expect("seq"))
        .bind(last.hash.0.to_vec())
        .execute(&mut *tx)
        .await
        .expect("chain head");
    for (w, parent, wa_name, crew) in &workspaces {
        sqlx::query(
            "INSERT INTO workareas (id, tenant_id, parent_id, name, status, crew) \
             VALUES ($1, $2, $3, $4, $5, $6)",
        )
        .bind(w)
        .bind(tenant)
        .bind(parent)
        .bind(wa_name)
        .bind(if parent.is_none() {
            "committed"
        } else {
            "development"
        })
        .bind((!crew.is_null()).then(|| crew.clone()))
        .execute(&mut *tx)
        .await
        .expect("workspace row");
    }
    for (key_id, role, principal, seq) in [
        (admin, "admin", "oml/admin", 6_i64),
        (writer, "writer", "crew/agent-7", 7),
    ] {
        sqlx::query(
            "INSERT INTO api_keys (id, tenant_id, hash, role, principal, held_by, \
             default_workarea_id, issued_seq) VALUES ($1, $2, $3, $4, $5, 'agent', $6, $7)",
        )
        .bind(key_id)
        .bind(tenant)
        .bind(Sha256Hash::digest(key_id.as_bytes()).0.to_vec())
        .bind(role)
        .bind(principal)
        .bind(root)
        .bind(seq)
        .execute(&mut *tx)
        .await
        .expect("key row");
    }
    tx.commit().await.expect("commit the PoC rows");
    let store = PgStore::connect(&serving_url(&db))
        .await
        .expect("connect")
        .with_owner_url(&owner_url(&db));
    store.migrate(&owner_url(&db)).await.expect("0006 applies");

    let app = App::new(
        store.clone(),
        MemSigner::new(oml_port_contracts::TEST_SEED),
        FixedClock::new(),
        SeqIdGen::new(),
        MarkerScanner::default(),
    );
    let assigned = app
        .name_rows_that_predate_names(&[tenant])
        .await
        .expect("the naming folds");
    assert_eq!(assigned.len(), 1);
    assert_eq!(assigned[0].journal_seq, last.envelope.seq + 1);
    let crews = &assigned[0].naming.crews;
    assert_eq!(crews.len(), 1, "one record per distinct crew object");
    let crew_id = crews[0].crew_id;
    let derived = |kind: NamedKind, id: Uuid| Name::derived(kind, id).as_str().to_owned();

    // Every row reads back with its name, path and crew, through the port.
    assert!(store.unnamed_rows(tenant).await.expect("read").is_empty());
    let named: Vec<(String, Option<Uuid>)> = {
        let mut rows = Vec::new();
        for w in [root, procurement, team, again] {
            let record = store
                .workspace(tenant, w)
                .await
                .expect("a named workspace is served")
                .expect("the node");
            rows.push((record.name.as_str().to_owned(), record.crew_id));
        }
        rows
    };
    assert_eq!(
        named,
        vec![
            ("universe".to_owned(), None),
            ("procurement".to_owned(), Some(crew_id)),
            (derived(NamedKind::Workspace, team), Some(crew_id)),
            (derived(NamedKind::Workspace, again), None),
        ]
    );
    let mut tx = conn.begin().await.expect("begin");
    sqlx::query("SELECT set_config('oml.tenant_id', $1, true)")
        .bind(tenant.to_string())
        .execute(&mut *tx)
        .await
        .expect("set tenant");
    let paths: Vec<String> =
        sqlx::query_scalar("SELECT path::text FROM workspaces WHERE tenant_id = $1 ORDER BY id")
            .bind(tenant)
            .fetch_all(&mut *tx)
            .await
            .expect("paths");
    let tenant_name: Option<String> =
        sqlx::query_scalar("SELECT name::text FROM tenants WHERE id = $1")
            .bind(tenant)
            .fetch_one(&mut *tx)
            .await
            .expect("the tenant's name");
    tx.rollback().await.expect("rollback");
    let team_path = format!("universe.{}", derived(NamedKind::Workspace, team));
    assert_eq!(
        paths,
        vec![
            "universe".to_owned(),
            "universe.procurement".to_owned(),
            team_path.clone(),
            format!("{team_path}.{}", derived(NamedKind::Workspace, again)),
        ]
    );
    assert_eq!(tenant_name.as_deref(), Some("oml"));
    let record = store
        .crew(tenant, crew_id)
        .await
        .expect("read")
        .expect("the crew record");
    assert_eq!(record.name.as_str(), derived(NamedKind::Crew, crew_id));
    assert_eq!(
        record.external_manager.as_deref(),
        Some("crewd.example.com")
    );
    for key in [admin, writer] {
        let key_name = Name::parse_reference(&derived(NamedKind::Key, key)).expect("a name");
        assert_eq!(
            store
                .resolve_name(tenant, NamedKind::Key, &key_name)
                .await
                .expect("resolve"),
            Some(key)
        );
    }

    let keys = KeySet::new(vec![test_signing_key().verifying_key()]);
    let verified = store
        .verify_stored_chain(tenant, &keys)
        .await
        .expect("the named chain verifies");
    assert_eq!(verified.seq, last.envelope.seq + 1);

    // A second run finds nothing to name and journals nothing.
    assert!(
        app.name_rows_that_predate_names(&[tenant])
            .await
            .expect("the second run")
            .is_empty()
    );
    assert_eq!(
        store.chain_head(tenant).await.expect("head").map(|h| h.seq),
        Some(verified.seq)
    );
    drop(conn);
    drop_dbs(&created).await;
}

// ---------------------------------------------------------------------------
// Keys into tenant tables carry tenant_id (migrations/0008_tenant_keys.sql)
// ---------------------------------------------------------------------------

/// Runs `statement`, which sets one column of a tenant's row to `$1` where
/// its key is `$2`, over the serving login under `tenant`, in a transaction
/// that rolls back; the refusal's SQLSTATE and constraint, or the rows it
/// changed.
async fn reference_under(
    store: &PgStore,
    tenant: Uuid,
    statement: &str,
    target: Uuid,
    row: Uuid,
) -> Result<u64, (String, Option<String>)> {
    let mut tx = store.pool().begin().await.expect("begin");
    sqlx::query("SELECT set_config('oml.tenant_id', $1, true)")
        .bind(tenant.to_string())
        .execute(&mut *tx)
        .await
        .expect("set tenant");
    let result = sqlx::query(statement)
        .bind(target)
        .bind(row)
        .execute(&mut *tx)
        .await;
    tx.rollback().await.expect("rollback");
    match result {
        Ok(done) => Ok(done.rows_affected()),
        Err(e) => {
            let db = e
                .as_database_error()
                .unwrap_or_else(|| panic!("not a database error: {e}"));
            Err((
                db.code().map(|c| c.into_owned()).unwrap_or_default(),
                db.constraint().map(str::to_owned),
            ))
        }
    }
}

/// The id of the journal event that created `memory` under `tenant`.
async fn created_event(store: &PgStore, tenant: Uuid, memory: Uuid) -> Uuid {
    let mut tx = store.pool().begin().await.expect("begin");
    sqlx::query("SELECT set_config('oml.tenant_id', $1, true)")
        .bind(tenant.to_string())
        .execute(&mut *tx)
        .await
        .expect("set tenant");
    let event: Uuid = sqlx::query_scalar("SELECT created_event_id FROM memories WHERE id = $1")
        .bind(memory)
        .fetch_one(&mut *tx)
        .await
        .expect("the memory's event");
    tx.rollback().await.expect("rollback");
    event
}

/// Commits a held memory under `rig`'s tenant, with its review_queue row
/// when `enqueue` is set.
async fn hold(
    store: &PgStore,
    rig: &mut ChainRig,
    workspace: Uuid,
    memory: Uuid,
    author: Uuid,
    enqueue: bool,
) {
    rig.commit(
        store,
        event_types::SUBMISSION_REMEMBER,
        json!({ "artifact_id": memory.to_string() }),
        MetadataFold::MemoryHeld {
            imported: None,
            memory: held_memory(rig.tenant_id, workspace, memory, "wanda", author, "held"),
            enqueue,
            findings: Box::default(),
        },
        None,
    )
    .await
    .expect("commit held");
}

/// Under tenant A, each reference 0008 rewrites refuses tenant B's row as it
/// refuses an id no row holds: `23503`, from the one constraint, so the
/// reference neither stores a cross-tenant id nor answers whether another
/// tenant holds one; tenant A's own row is accepted. PostgreSQL runs a
/// foreign-key check without row-level security, so the key carries
/// `tenant_id` (postgres-schema.md "Keys into tenant tables"; ADR-0034 d12,
/// d10 step 3).
#[tokio::test]
async fn under_tenant_a_a_reference_to_tenant_bs_row_fails_as_one_to_a_random_id_does() {
    if !splits().await {
        return;
    }
    let created = Mutex::new(Vec::new());
    let store = fresh_store(&created).await;
    let mut a = ChainRig::new(180);
    a.seed_chain(&store, 0).await;
    let mut b = ChainRig::new(181);
    b.seed_chain(&store, 0).await;
    let (a_root, a_child, b_root) = (
        Uuid::from_u128(0xB180),
        Uuid::from_u128(0xB181),
        Uuid::from_u128(0xB190),
    );
    a.create_workspace(
        &store,
        workspace_record(a.tenant_id, a_root, None, "universe"),
    )
    .await;
    a.create_workspace(
        &store,
        workspace_record(a.tenant_id, a_child, Some(a_root), "child"),
    )
    .await;
    b.create_workspace(
        &store,
        workspace_record(b.tenant_id, b_root, None, "universe"),
    )
    .await;
    let (a_key, b_key) = (Uuid::from_u128(0xD180), Uuid::from_u128(0xD190));
    a.issue_key(
        &store,
        key_record(a.tenant_id, a_key, Role::Contributor, None),
    )
    .await;
    b.issue_key(
        &store,
        key_record(b.tenant_id, b_key, Role::Contributor, None),
    )
    .await;
    let (a_memory, b_memory) = (Uuid::from_u128(0xC180), Uuid::from_u128(0xC190));
    // Tenant B's memory holds no review_queue row: review_queue's primary key
    // is the global memory_id, so moving tenant A's queue row onto a queued B
    // memory fails the unique check (23505) before the foreign key's AFTER
    // trigger runs, and the test would not reach the reference it proves.
    hold(&store, &mut a, a_child, a_memory, a_key, true).await;
    hold(&store, &mut b, b_root, b_memory, b_key, false).await;
    let a_event = created_event(&store, a.tenant_id, a_memory).await;
    let b_event = created_event(&store, b.tenant_id, b_memory).await;

    // Through the adapter: the 23503 is the backend's refusal, word for word
    // the one an id no row holds gets.
    let mut refusals = Vec::new();
    for (stray, parent) in [(0xB182, b_root), (0xB183, Uuid::from_u128(0x0BAD_B183))] {
        let stray = Uuid::from_u128(stray);
        refusals.push(
            a.commit(
                &store,
                event_types::WORKSPACE_CREATE,
                json!({ "workspace_id": stray.to_string(), "name": "stray" }),
                MetadataFold::WorkspaceCreated(workspace_record(
                    a.tenant_id,
                    stray,
                    Some(parent),
                    "stray",
                )),
                None,
            )
            .await,
        );
    }
    assert!(
        matches!(&refusals[0], Err(StoreError::Backend(m)) if m.contains("workspaces_parent_id_fkey")),
        "a workspace under tenant B's node is the backend's refusal, got {:?}",
        refusals[0]
    );
    assert_eq!(refusals[0], refusals[1]);

    // (constraint, the statement over tenant A's row, that row, tenant A's
    // own target, tenant B's)
    let keys = [
        (
            "workspaces_parent_id_fkey",
            "UPDATE workspaces SET parent_id = $1 WHERE id = $2",
            a_child,
            a_root,
            b_root,
        ),
        (
            "memories_created_event_id_fkey",
            "UPDATE memories SET created_event_id = $1 WHERE id = $2",
            a_memory,
            a_event,
            b_event,
        ),
        (
            "review_queue_memory_id_fkey",
            "UPDATE review_queue SET memory_id = $1 WHERE memory_id = $2",
            a_memory,
            a_memory,
            b_memory,
        ),
        (
            "api_keys_default_workspace_id_fkey",
            "UPDATE api_keys SET default_workspace_id = $1 WHERE id = $2",
            a_key,
            a_root,
            b_root,
        ),
        (
            "api_keys_rotated_from_fkey",
            "UPDATE api_keys SET rotated_from = $1 WHERE id = $2",
            a_key,
            a_key,
            b_key,
        ),
    ];
    for (constraint, statement, row, own, other) in keys {
        assert_eq!(
            reference_under(&store, a.tenant_id, statement, own, row).await,
            Ok(1),
            "{constraint}: tenant A's own row is accepted"
        );
        let random = reference_under(
            &store,
            a.tenant_id,
            statement,
            Uuid::from_u128(0x0BAD_0008),
            row,
        )
        .await;
        let foreign = reference_under(&store, a.tenant_id, statement, other, row).await;
        assert_eq!(
            random,
            Err(("23503".to_owned(), Some(constraint.to_owned()))),
            "{constraint}: an id no row holds is refused by the one constraint"
        );
        assert_eq!(
            foreign, random,
            "{constraint}: tenant B's row is refused as an id no row holds is"
        );
    }
    drop_dbs(&created).await;
}

/// Every foreign key into a table that has a `tenant_id` column pairs the
/// referencing row's `tenant_id` with the referenced row's, read off
/// `pg_constraint`; the provider-level references `journal.api_key_id` and
/// `api_keys.issued_by` hold no foreign key at all (ADR-0034 d12, d10 step
/// 3).
#[tokio::test]
async fn pg_constraint_shows_every_foreign_key_into_a_table_with_tenant_id_carrying_tenant_id() {
    if !splits().await {
        return;
    }
    let created = Mutex::new(Vec::new());
    let store = fresh_store(&created).await;
    let rows: Vec<(String, String, bool)> = sqlx::query_as(
        "SELECT c.conrelid::regclass::text, c.conname::text, \
                EXISTS (SELECT 1 FROM unnest(c.conkey, c.confkey) AS k (l, r) \
                          JOIN pg_attribute la ON la.attrelid = c.conrelid AND la.attnum = k.l \
                          JOIN pg_attribute ra ON ra.attrelid = c.confrelid AND ra.attnum = k.r \
                         WHERE la.attname = 'tenant_id' AND ra.attname = 'tenant_id') \
           FROM pg_constraint c \
          WHERE c.contype = 'f' \
            AND c.connamespace = 'public'::regnamespace \
            AND EXISTS (SELECT 1 FROM pg_attribute a \
                         WHERE a.attrelid = c.confrelid AND a.attname = 'tenant_id' \
                           AND NOT a.attisdropped) \
          ORDER BY 1, 2",
    )
    .fetch_all(store.pool())
    .await
    .expect("the foreign keys into tenant tables");
    let lacking: Vec<String> = rows
        .iter()
        .filter(|(_, _, carries)| !carries)
        .map(|(table, name, _)| format!("{table}.{name}"))
        .collect();
    assert_eq!(lacking, Vec::<String>::new(), "keys without tenant_id");
    let carrying: Vec<&str> = rows.iter().map(|(_, name, _)| name.as_str()).collect();
    for rewritten in [
        "workspaces_parent_id_fkey",
        "memories_created_event_id_fkey",
        "review_queue_memory_id_fkey",
        "api_keys_default_workspace_id_fkey",
        "api_keys_rotated_from_fkey",
    ] {
        assert!(
            carrying.contains(&rewritten),
            "{rewritten} is among the keys read, got {carrying:?}"
        );
    }
    let provider_level: Vec<String> = sqlx::query_scalar(
        "SELECT c.conname::text FROM pg_constraint c \
          WHERE c.contype = 'f' \
            AND ((c.conrelid = 'journal'::regclass \
                  AND c.conkey @> ARRAY[(SELECT attnum FROM pg_attribute \
                                          WHERE attrelid = 'journal'::regclass \
                                            AND attname = 'api_key_id')]) \
              OR (c.conrelid = 'api_keys'::regclass \
                  AND c.conkey @> ARRAY[(SELECT attnum FROM pg_attribute \
                                          WHERE attrelid = 'api_keys'::regclass \
                                            AND attname = 'issued_by')]))",
    )
    .fetch_all(store.pool())
    .await
    .expect("the provider-level references' keys");
    assert_eq!(provider_level, Vec::<String>::new());
    drop_dbs(&created).await;
}

/// An operator key, whose `tenant_id` is NULL, issues a tenant's first admin
/// key: the `key.issued` event names it as `api_key_id` and the key's row as
/// `issued_by`, neither of which a key carrying `tenant_id` could match, so
/// 0008 drops both foreign keys, and a provider-level row's own references
/// are not required to match (MATCH SIMPLE) (http-api.md; ADR-0034 d12).
#[tokio::test]
async fn an_operator_key_with_tenant_id_null_still_issues_a_tenants_first_admin_key() {
    if !splits().await {
        return;
    }
    let created = Mutex::new(Vec::new());
    let store = fresh_store(&created).await;
    let operator = Uuid::from_u128(0xD1A0);
    // Provider-level rows are the operator path's, which is not built; the
    // owner writes this one with FORCE lifted and restored inside its one
    // transaction (postgres-schema.md row-level security).
    let mut owner = owner_conn(&store).await;
    let mut tx = owner.begin().await.expect("begin");
    sqlx::query("ALTER TABLE api_keys NO FORCE ROW LEVEL SECURITY")
        .execute(&mut *tx)
        .await
        .expect("the owner lifts FORCE");
    sqlx::query(
        "INSERT INTO api_keys (id, tenant_id, hash, credential, role, principal, issued_seq, \
         rotated_from) VALUES ($1, NULL, $2, 'bearer', 'operator', 'provider/operator', 1, $3)",
    )
    .bind(operator)
    .bind(vec![0xA0_u8; 32])
    .bind(Uuid::from_u128(0x0BAD_D1A0))
    .execute(&mut *tx)
    .await
    .expect("an operator key whose rotated_from no row holds: MATCH SIMPLE skips a NULL tenant");
    sqlx::query("ALTER TABLE api_keys FORCE ROW LEVEL SECURITY")
        .execute(&mut *tx)
        .await
        .expect("the owner restores FORCE");
    tx.commit().await.expect("commit the operator key");
    drop(owner);

    let tenant = Uuid::from_u128(0xA000_01A0);
    let admin = Uuid::from_u128(0xD1A1);
    let key = test_signing_key();
    let mut head: Option<SignedEnvelope> = None;
    let mut stamps = 0_u32;
    for (event_type, payload, fold) in [
        (
            event_types::TENANT_GENESIS,
            json!({ "tenant_name": "first-admin" }),
            MetadataFold::TenantGenesis {
                name: name("first-admin"),
            },
        ),
        (
            event_types::KEY_ISSUED,
            json!({ "key_id": admin.to_string(), "value_disclosed": false }),
            MetadataFold::KeyIssued(key_record(tenant, admin, Role::Admin, Some(operator))),
        ),
    ] {
        stamps += 1;
        let draft = EventDraft {
            tenant_id: tenant,
            event_id: Uuid::from_u128(0xE1A0 + u128::from(stamps)),
            event_type: event_type.to_owned(),
            principal: "provider/operator".to_owned(),
            api_key_id: Some(operator),
            at: EventTime::parse(&format!("2026-11-03T12:00:0{stamps}.000000Z")).expect("time"),
            payload,
        };
        let envelope = next_envelope(head.as_ref(), draft).expect("a lawful draft");
        let event = sign(envelope, &key).expect("sign");
        store
            .commit(CommitRequest {
                event: event.clone(),
                fold,
                outbox: OutboxRow {
                    event_id: event.envelope.event_id,
                    topic: event.envelope.event_type.clone(),
                    payload: json!({ "seq": event.envelope.seq }),
                },
                idempotency: None,
                ceiling: None,
                written: None,
            })
            .await
            .expect("the operator's commit");
        head = Some(event);
    }

    let mut tx = store.pool().begin().await.expect("begin");
    sqlx::query("SELECT set_config('oml.tenant_id', $1, true)")
        .bind(tenant.to_string())
        .execute(&mut *tx)
        .await
        .expect("set tenant");
    let issued_by: Option<Uuid> =
        sqlx::query_scalar("SELECT issued_by FROM api_keys WHERE id = $1")
            .bind(admin)
            .fetch_one(&mut *tx)
            .await
            .expect("the admin key");
    let authors: Vec<Option<Uuid>> =
        sqlx::query_scalar("SELECT api_key_id FROM journal ORDER BY seq")
            .fetch_all(&mut *tx)
            .await
            .expect("the tenant's events");
    tx.rollback().await.expect("rollback");
    assert_eq!(issued_by, Some(operator));
    assert_eq!(authors, vec![Some(operator), Some(operator)]);
    drop_dbs(&created).await;
}

// ---------------------------------------------------------------------------
// Per-tenant FTS partitions (migrations/0009_memories_partitions.sql;
// ADR-0034 d11, d13, d10 step 4)
// ---------------------------------------------------------------------------

/// The partition `memories` holds `tenant`'s rows in, as 0009 and
/// `create_tenant_partitions` name it: its id in 32 hex digits, never its
/// name (ADR-0034 d11).
fn partition_of(tenant: Uuid) -> String {
    format!("memories_t_{}", tenant.simple())
}

/// How `partition`'s catalog rows read: (a partition of `memories`, owned
/// by `owner`, `ENABLE` and `FORCE ROW LEVEL SECURITY`, policies), or
/// `None` when no such relation exists.
async fn partition_fence(
    conn: &mut PgConnection,
    partition: &str,
    owner: &str,
) -> Option<(bool, bool, bool, bool, i64)> {
    sqlx::query_as(
        "SELECT c.relispartition \
                AND EXISTS (SELECT 1 FROM pg_inherits i \
                             WHERE i.inhrelid = c.oid AND i.inhparent = 'memories'::regclass), \
                pg_get_userbyid(c.relowner) = $2, c.relrowsecurity, c.relforcerowsecurity, \
                (SELECT count(*) FROM pg_policy p WHERE p.polrelid = c.oid) \
           FROM pg_class c \
          WHERE c.relnamespace = 'public'::regnamespace AND c.relname = $1",
    )
    .bind(partition)
    .bind(owner)
    .fetch_optional(conn)
    .await
    .expect("the partition's catalog row")
}

/// The owner role of `store`'s role pair.
async fn owner_role(store: &PgStore) -> String {
    let db: String = sqlx::query_scalar("SELECT current_database()::text")
        .fetch_one(store.pool())
        .await
        .expect("database name");
    format!("{db}_owner")
}

/// How many `tenants` rows hold `tenant`, read over the serving login with
/// `tenant` set.
async fn tenant_rows(store: &PgStore, tenant: Uuid) -> i64 {
    let mut tx = store.pool().begin().await.expect("begin");
    sqlx::query("SELECT set_config('oml.tenant_id', $1, true)")
        .bind(tenant.to_string())
        .execute(&mut *tx)
        .await
        .expect("set tenant");
    let n: i64 = sqlx::query_scalar("SELECT count(*) FROM tenants WHERE id = $1")
        .bind(tenant)
        .fetch_one(&mut *tx)
        .await
        .expect("tenant rows");
    tx.rollback().await.expect("rollback");
    n
}

/// The owner creates a tenant's partition before the commit whose fold
/// creates its row: once `create_tenant_partitions` returns, the partition
/// is attached to `memories`, owned by the owner, fenced with `ENABLE` and
/// `FORCE ROW LEVEL SECURITY` and a policy, while no tenant row exists;
/// the genesis commit then creates the row, and the tenant's memories land
/// in its partition (ADR-0034 d11, d10 step 4).
#[tokio::test]
async fn a_tenants_fenced_partition_exists_before_its_row_commits() {
    if !splits().await {
        return;
    }
    let created = Mutex::new(Vec::new());
    let store = fresh_store(&created).await;
    let owner = owner_role(&store).await;
    let tenant = Uuid::from_u128(0xA000_0000 + 200);
    let mut conn = owner_conn(&store).await;
    assert_eq!(
        partition_fence(&mut conn, &partition_of(tenant), &owner).await,
        None,
        "no partition before the call"
    );

    store
        .create_tenant_partitions(tenant)
        .await
        .expect("the owner creates the partition");
    assert_eq!(
        partition_fence(&mut conn, &partition_of(tenant), &owner).await,
        Some((true, true, true, true, 1)),
        "attached, the owner's, ENABLE and FORCE, one policy"
    );
    assert_eq!(tenant_rows(&store, tenant).await, 0, "no tenant row yet");

    let mut rig = ChainRig::new(200);
    assert_eq!(rig.tenant_id, tenant);
    // The rig's own genesis would ask for the partition again; this one
    // commits the row onto the partition the call above created.
    let first = rig.next_event(
        event_types::TENANT_GENESIS,
        json!({ "tenant_name": rig.tenant_name.as_str() }),
    );
    store
        .commit(CommitRequest {
            event: first.clone(),
            fold: rig.genesis_fold(),
            outbox: OutboxRow {
                event_id: first.envelope.event_id,
                topic: first.envelope.event_type.clone(),
                payload: json!({ "seq": 1 }),
            },
            idempotency: None,
            ceiling: None,
            written: None,
        })
        .await
        .expect("the genesis commits");
    assert_eq!(tenant_rows(&store, tenant).await, 1, "the row committed");
    drop(conn);
    drop_dbs(&created).await;
}

/// A bootstrap whose genesis commit fails after its partition committed
/// leaves that partition: empty, the owner's and fenced, so the checks
/// after migrating accept it, and the retry mints a fresh id with a
/// partition of its own (ADR-0034 d5, d11).
#[tokio::test]
async fn a_partition_left_by_a_failed_genesis_commit_is_empty_fenced_and_accepted_by_the_d5_checks()
{
    if !splits().await {
        return;
    }
    let created = Mutex::new(Vec::new());
    let (_name, store, owner) = migrated_pair(&created).await;
    let owner_name = owner_role(&store).await;
    let app = App::new(
        store.clone(),
        MemSigner::new(oml_port_contracts::TEST_SEED),
        FixedClock::new(),
        SeqIdGen::new(),
        MarkerScanner::default(),
    );
    let request = BootstrapRequest {
        tenant_name: name("acme"),
        admin_key_name: name("root-admin"),
        admin_principal: "alice-admin".to_owned(),
    };
    let first = app
        .bootstrap_tenant(&request)
        .await
        .expect("the first tenant");
    let refused = app
        .bootstrap_tenant(&request)
        .await
        .expect_err("a second tenant under the name is refused at its genesis commit");
    assert!(matches!(refused, AppError::NameTaken { .. }), "{refused:?}");

    let partitions: Vec<String> = sqlx::query_scalar(
        "SELECT c.relname::text FROM pg_inherits i JOIN pg_class c ON c.oid = i.inhrelid \
          WHERE i.inhparent = 'memories'::regclass ORDER BY 1",
    )
    .fetch_all(&owner)
    .await
    .expect("the partitions");
    assert_eq!(partitions.len(), 2, "{partitions:?}");
    let orphan = partitions
        .iter()
        .find(|p| **p != partition_of(first.tenant_id))
        .expect("the partition the refused genesis left")
        .clone();
    let orphan_id = Uuid::parse_str(orphan.trim_start_matches("memories_t_")).expect("a hex id");
    assert_eq!(tenant_rows(&store, orphan_id).await, 0, "no tenant row");

    let mut conn = owner_conn(&store).await;
    assert_eq!(
        partition_fence(&mut conn, &orphan, &owner_name).await,
        Some((true, true, true, true, 1)),
        "the orphan is the owner's and fenced"
    );
    sqlx::query("SELECT set_config('oml.tenant_id', $1, false)")
        .bind(orphan_id.to_string())
        .execute(&mut conn)
        .await
        .expect("the orphan's tenant set");
    let rows: i64 = sqlx::query_scalar(&format!("SELECT count(*) FROM {orphan}"))
        .fetch_one(&mut conn)
        .await
        .expect("the orphan's rows");
    assert_eq!(rows, 0, "the orphan is empty");
    drop(conn);
    role_split_postflight(&owner, store.pool())
        .await
        .expect("the checks after migrating accept the orphan");

    let retry = app
        .bootstrap_tenant(&BootstrapRequest {
            tenant_name: name("acme-two"),
            ..request
        })
        .await
        .expect("the retry");
    assert_ne!(retry.tenant_id, orphan_id, "the retry mints a fresh id");
    owner.close().await;
    store.pool().close().await;
    drop_dbs(&created).await;
}

/// Every relation an `EXPLAIN (FORMAT JSON)` plan names.
fn plan_relations(plan: &Value, found: &mut std::collections::BTreeSet<String>) {
    match plan {
        Value::Object(node) => {
            if let Some(Value::String(relation)) = node.get("Relation Name") {
                found.insert(relation.clone());
            }
            for value in node.values() {
                plan_relations(value, found);
            }
        }
        Value::Array(items) => {
            for item in items {
                plan_relations(item, found);
            }
        }
        _ => {}
    }
}

/// The adapter's FTS reads, their statement text as the adapter runs it,
/// planned under tenant A over the serving login, scan tenant A's partition
/// alone: pruned at planning under a custom plan, and at executor start
/// under a generic one (ADR-0034 d11).
#[tokio::test]
async fn the_adapters_fts_read_scans_its_tenants_partition_alone() {
    if !splits().await {
        return;
    }
    let created = Mutex::new(Vec::new());
    let store = fresh_store(&created).await;
    let mut tenants = Vec::new();
    for seed in [210_u64, 211] {
        let mut rig = ChainRig::new(seed);
        rig.seed_chain(&store, 0).await;
        tenants.push(rig.tenant_id);
    }
    let a = tenants[0];
    let readable = Uuid::from_u128(0xB210);
    let author = Uuid::from_u128(0xD210);
    let mut conn = store.pool().acquire().await.expect("serving connection");
    let (fts, held) = (oml_pg::recall_fts_sql(), oml_pg::recall_own_held_sql());
    for (statement, types, args) in [
        (
            fts.as_str(),
            "uuid, uuid[], text, text[], bigint",
            format!("'{a}', '{{{}}}', 'runbook', '{{memory}}', 10", readable),
        ),
        (
            held.as_str(),
            "uuid, uuid[], uuid[], text, text[], bigint",
            format!(
                "'{a}', '{{{}}}', '{{{}}}', 'runbook', '{{memory}}', 10",
                author, readable
            ),
        ),
    ] {
        for mode in ["force_custom_plan", "force_generic_plan"] {
            let mut tx = conn.begin().await.expect("begin");
            sqlx::query("SELECT set_config('oml.tenant_id', $1, true)")
                .bind(a.to_string())
                .execute(&mut *tx)
                .await
                .expect("set tenant");
            tx.execute(format!("SET LOCAL plan_cache_mode = {mode}").as_str())
                .await
                .expect("plan cache mode");
            tx.execute(format!("PREPARE oml_fts_probe ({types}) AS {statement}").as_str())
                .await
                .expect("prepare the adapter's statement");
            let plan: Value = sqlx::query_scalar(&format!(
                "EXPLAIN (FORMAT JSON) EXECUTE oml_fts_probe ({args})"
            ))
            .fetch_one(&mut *tx)
            .await
            .expect("explain");
            // A prepared statement outlives its transaction.
            tx.execute("DEALLOCATE oml_fts_probe")
                .await
                .expect("deallocate");
            tx.rollback().await.expect("rollback");
            let mut relations = std::collections::BTreeSet::new();
            plan_relations(&plan, &mut relations);
            // A document's passages are read from their one table by its
            // key, tenant first, gated by the row's kind (ADR-0081 d4); a
            // custom plan for kinds without `document` prunes that branch.
            relations.remove("document_passages");
            assert_eq!(
                relations.into_iter().collect::<Vec<_>>(),
                vec![partition_of(a)],
                "{mode}: {plan}"
            );
        }
    }
    drop(conn);
    drop_dbs(&created).await;
}

/// The partitions of `memories` an `EXPLAIN (FORMAT JSON)` plan scans or
/// updates; an UPDATE's ModifyTable names the parent itself, and its
/// target partitions under "Target Tables".
fn plan_memories_partitions(plan: &Value) -> Vec<String> {
    let mut relations = std::collections::BTreeSet::new();
    plan_relations(plan, &mut relations);
    relations
        .into_iter()
        .filter(|r| r.starts_with("memories_t_"))
        .collect()
}

/// The `memories` partitions an `EXPLAIN (FORMAT JSON)` plan scans: every
/// plan node's relation, the UPDATE's "Target Tables" left out.
fn plan_memories_scanned(plan: &Value) -> Vec<String> {
    fn walk(plan: &Value, found: &mut std::collections::BTreeSet<String>) {
        match plan {
            Value::Object(node) => {
                if node.get("Node Type").and_then(Value::as_str) != Some("ModifyTable")
                    && let Some(Value::String(relation)) = node.get("Relation Name")
                {
                    found.insert(relation.clone());
                }
                for (key, value) in node {
                    if key != "Target Tables" {
                        walk(value, found);
                    }
                }
            }
            Value::Array(items) => items.iter().for_each(|i| walk(i, found)),
            _ => {}
        }
    }
    let mut found = std::collections::BTreeSet::new();
    walk(plan, &mut found);
    found
        .into_iter()
        .filter(|r| r.starts_with("memories_t_"))
        .collect()
}

/// Each scan of a `memories` partition in an `EXPLAIN (FORMAT JSON)`
/// plan, as its alias and the conditions it carries ("Index Cond",
/// "Recheck Cond" and "Filter", joined).
fn plan_memories_scans(plan: &Value, found: &mut Vec<(String, String)>) {
    match plan {
        Value::Object(node) => {
            if let (Some(Value::String(relation)), Some(_)) =
                (node.get("Relation Name"), node.get("Node Type"))
                && relation.starts_with("memories_t_")
            {
                let conditions = ["Index Cond", "Recheck Cond", "Filter"]
                    .iter()
                    .filter_map(|c| node.get(*c).and_then(Value::as_str))
                    .collect::<Vec<_>>()
                    .join(" ");
                let alias = node.get("Alias").and_then(Value::as_str).unwrap_or("");
                found.push((alias.to_owned(), conditions));
            }
            for value in node.values() {
                plan_memories_scans(value, found);
            }
        }
        Value::Array(items) => {
            for item in items {
                plan_memories_scans(item, found);
            }
        }
        _ => {}
    }
}

/// A claim edge's lineage widening names its tenant on every statement on
/// `memories`: planned under tenant A over the serving login, the
/// adapter's statement scans tenant A's partition alone under a custom plan
/// and a generic one, planned and executed, and its custom plan, the one
/// the adapter runs it under, targets that partition alone; each scan of it
/// under the custom plan carries the bound tenant, not row security's
/// alone; run through the proposal fold, it widens tenant A's rows
/// and leaves tenant B's rows with the same ids, the same authors and the
/// same derivation exactly as they were held (ADR-0034 d11, d13; ADR-0001
/// d2).
#[tokio::test]
async fn the_widening_statement_names_its_tenant_and_touches_no_other_tenants_rows() {
    if !splits().await {
        return;
    }
    let created = Mutex::new(Vec::new());
    let store = fresh_store(&created).await;
    let (x, y, z) = (
        Uuid::from_u128(0xC230_0001),
        Uuid::from_u128(0xC230_0002),
        Uuid::from_u128(0xC230_0003),
    );
    let (ann, bob) = (Uuid::from_u128(0xD230_000A), Uuid::from_u128(0xD230_000B));
    let workspace = Uuid::from_u128(0xB230);
    let mut rigs = Vec::new();
    let mut held = Vec::new();
    for seed in [230_u64, 231] {
        let mut rig = ChainRig::new(seed);
        rig.seed_chain(&store, 0).await;
        let tenant = rig.tenant_id;
        let proposer = key_record(
            tenant,
            Uuid::from_u128((u128::from(seed) << 32) | 0x02),
            Role::Reviewer,
            None,
        );
        rig.issue_key(&store, proposer.clone()).await;
        let mut child = held_memory(tenant, workspace, z, "carol", ann, "child");
        child.derives_from = vec![x];
        child.lineage_principals = vec!["ann".to_owned(), "carol".to_owned()];
        for memory in [
            held_memory(tenant, workspace, x, "ann", ann, "source"),
            held_memory(tenant, workspace, y, "bob", bob, "target"),
            child,
        ] {
            rig.commit(
                &store,
                event_types::SUBMISSION_REMEMBER,
                json!({ "artifact_id": memory.memory_id.to_string() }),
                MetadataFold::MemoryHeld {
                    imported: None,
                    memory: memory.clone(),
                    enqueue: false,
                    findings: Box::default(),
                },
                None,
            )
            .await
            .expect("commit held");
            held.push(memory);
        }
        rigs.push((rig, proposer));
    }
    let (a, b) = (rigs[0].0.tenant_id, rigs[1].0.tenant_id);

    let mut conn = store.pool().acquire().await.expect("serving connection");
    for mode in ["force_custom_plan", "force_generic_plan"] {
        let mut tx = conn.begin().await.expect("begin");
        sqlx::query("SELECT set_config('oml.tenant_id', $1, true)")
            .bind(a.to_string())
            .execute(&mut *tx)
            .await
            .expect("set tenant");
        tx.execute(format!("SET LOCAL plan_cache_mode = {mode}").as_str())
            .await
            .expect("plan cache mode");
        tx.execute(
            format!(
                "PREPARE oml_widen_probe (uuid, uuid, uuid) AS {}",
                oml_pg::WIDEN_LINEAGE
            )
            .as_str(),
        )
        .await
        .expect("prepare the adapter's statement");
        let plan: Value = sqlx::query_scalar(&format!(
            "EXPLAIN (FORMAT JSON) EXECUTE oml_widen_probe ('{a}', '{x}', '{y}')"
        ))
        .fetch_one(&mut *tx)
        .await
        .expect("explain");
        let analyzed: Value = sqlx::query_scalar(&format!(
            "EXPLAIN (ANALYZE, FORMAT JSON) EXECUTE oml_widen_probe ('{a}', '{x}', '{y}')"
        ))
        .fetch_one(&mut *tx)
        .await
        .expect("explain analyze");
        let version: i32 = sqlx::query_scalar("SELECT current_setting('server_version_num')::int")
            .fetch_one(&mut *tx)
            .await
            .expect("server version");
        tx.execute("DEALLOCATE oml_widen_probe")
            .await
            .expect("deallocate");
        tx.rollback().await.expect("rollback");
        // Every scan of `memories`, planned and executed, is tenant A's
        // partition: under a generic plan by executor-start pruning, each
        // Append's other subplans removed.
        assert_eq!(
            plan_memories_scanned(&plan),
            vec![partition_of(a)],
            "{mode}: {plan}"
        );
        assert_eq!(
            plan_memories_scanned(&analyzed),
            vec![partition_of(a)],
            "{mode}, executed: {analyzed}"
        );
        // The UPDATE's target list: the custom plan, which the adapter runs
        // the statement under, names tenant A's partition alone on every
        // version. A generic plan names it alone from PostgreSQL 18, which
        // prunes result relations at executor start; PostgreSQL 17 lists
        // every partition as a target there, opened and never scanned, which
        // the executed plan above shows.
        if mode == "force_custom_plan" || version >= 180_000 {
            assert_eq!(
                plan_memories_partitions(&plan),
                vec![partition_of(a)],
                "{mode} on {version}: {plan}"
            );
        }
        // Row security alone would prune the same way, so the custom plan's
        // scans must each carry the bound tenant itself: the statement's own
        // `m.tenant_id = $1`, not the policy's `current_setting` (ADR-0034
        // d13).
        if mode == "force_custom_plan" {
            let mut scans = Vec::new();
            plan_memories_scans(&plan, &mut scans);
            assert!(!scans.is_empty(), "the widening scans memories: {plan}");
            let named = format!("tenant_id = '{a}'::uuid");
            for (alias, conditions) in scans {
                assert!(
                    conditions.contains(&named),
                    "scan {alias} names its tenant: {conditions}"
                );
            }
        }
    }
    drop(conn);

    let (rig, proposer) = &mut rigs[0];
    let event = rig.next_event(
        event_types::CLAIM_EDGE_PROPOSED,
        json!({ "edge_id": Uuid::from_u128(0xE230).to_string() }),
    );
    let edge = ClaimEdgeRecord {
        edge_id: Uuid::from_u128(0xE230),
        tenant_id: a,
        src_artifact_id: x,
        dst_artifact_id: y,
        label: "acme:supports".to_owned(),
        state: EdgeState::Pending,
        proposer_key_id: proposer.key_id,
        proposer_principal: proposer.principal.clone(),
        ratifier_key_id: None,
        created_at: event.envelope.at.clone(),
        proposer_person: None,
    };
    store
        .commit(CommitRequest {
            outbox: OutboxRow {
                event_id: event.envelope.event_id,
                topic: event.envelope.event_type.clone(),
                payload: json!({ "seq": event.envelope.seq }),
            },
            event,
            fold: MetadataFold::ClaimEdgeProposed(edge),
            idempotency: None,
            ceiling: None,
            written: None,
        })
        .await
        .expect("the proposal commits");

    let closure = |m: oml_app::types::MemoryRecord| (m.lineage_principals, m.lineage_key_ids);
    for id in [x, y, z] {
        let widened = store.memory(a, id).await.expect("read").expect("held");
        assert_eq!(
            closure(widened),
            (
                if id == z {
                    vec!["ann".to_owned(), "bob".to_owned(), "carol".to_owned()]
                } else {
                    vec!["ann".to_owned(), "bob".to_owned()]
                },
                vec![ann, bob]
            ),
            "tenant A's {id} gains the authors the edge joins"
        );
    }
    for memory in held.into_iter().filter(|m| m.tenant_id == b) {
        let stored = store
            .memory(b, memory.memory_id)
            .await
            .expect("read")
            .expect("held");
        assert_eq!(
            closure(stored),
            closure(memory.clone()),
            "tenant B's {} is as it was held",
            memory.memory_id
        );
    }
    drop_dbs(&created).await;
}

/// No partition's statistics reach the serving role: it holds no privilege
/// on a partition, and the parent's row security hides the parent's, while
/// the owner's view, the control, shows each partition's FTS index's
/// (ADR-0034 d1, d11).
#[tokio::test]
async fn the_serving_role_sees_no_partitions_pg_stats() {
    if !splits().await {
        return;
    }
    let created = Mutex::new(Vec::new());
    let store = fresh_store(&created).await;
    let mut tenants = Vec::new();
    for seed in [220_u64, 221] {
        let mut rig = ChainRig::new(seed);
        rig.seed_chain(&store, 0).await;
        let wa = Uuid::from_u128(0xB000 + u128::from(seed));
        for n in 0..4_u128 {
            hold(
                &store,
                &mut rig,
                wa,
                Uuid::from_u128((u128::from(seed) << 16) | n),
                Uuid::from_u128(0xD000 + u128::from(seed)),
                false,
            )
            .await;
        }
        tenants.push(rig.tenant_id);
    }
    let mut owner = owner_conn(&store).await;
    owner.execute("ANALYZE").await.expect("the owner analyses");
    let stats = "SELECT count(*) FROM pg_stats \
                  WHERE schemaname = 'public' AND tablename::text LIKE 'memories%'";
    let serving: i64 = sqlx::query_scalar(stats)
        .fetch_one(store.pool())
        .await
        .expect("the serving role's pg_stats");
    assert_eq!(serving, 0, "the serving role sees no memories statistics");
    // The partition is FORCE ROW LEVEL SECURITY and the owner bypasses
    // nothing, so `pg_stats` hides the partition's own columns from the owner
    // too; the control is the statistics of the partition's index attached to
    // `memories_claim_fts`, which stay in the owner's view (spike 3 S3.1).
    for tenant in tenants {
        let shown: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM pg_stats s \
               JOIN pg_class i ON i.relname = s.tablename \
                              AND i.relnamespace = 'public'::regnamespace \
               JOIN pg_index x ON x.indexrelid = i.oid \
               JOIN pg_inherits h ON h.inhrelid = i.oid \
              WHERE s.schemaname = 'public' \
                AND x.indrelid = $1::regclass \
                AND h.inhparent = 'memories_claim_fts'::regclass",
        )
        .bind(partition_of(tenant))
        .fetch_one(&mut owner)
        .await
        .expect("the owner's pg_stats");
        assert!(
            shown > 0,
            "control: the owner sees the statistics of {}'s FTS index",
            partition_of(tenant)
        );
    }
    drop(owner);
    drop_dbs(&created).await;
}

/// The checks after migrating read partitions as tables: a tenant's
/// partition passes them, and with `FORCE` lifted on it they refuse it
/// with `table_unfenced` (ADR-0034 d5, d11).
#[tokio::test]
async fn d5_holds_over_partitions() {
    if !splits().await {
        return;
    }
    let created = Mutex::new(Vec::new());
    let (_name, store, owner) = migrated_pair(&created).await;
    let mut rig = ChainRig::new(230);
    rig.seed_chain(&store, 0).await;
    role_split_postflight(&owner, store.pool())
        .await
        .expect("control: a fenced partition passes");
    let partition = partition_of(rig.tenant_id);
    sqlx::query(&format!(
        "ALTER TABLE {partition} NO FORCE ROW LEVEL SECURITY"
    ))
    .execute(&owner)
    .await
    .expect("the owner lifts FORCE on the partition");
    assert_eq!(
        refused(
            role_split_postflight(&owner, store.pool()).await,
            "a partition without FORCE"
        ),
        RoleSplitReason::TableUnfenced
    );
    sqlx::query(&format!("ALTER TABLE {partition} FORCE ROW LEVEL SECURITY"))
        .execute(&owner)
        .await
        .expect("the owner restores FORCE");
    role_split_postflight(&owner, store.pool())
        .await
        .expect("control: FORCE restored passes");
    owner.close().await;
    store.pool().close().await;
    drop_dbs(&created).await;
}

/// An attach that waits on a lock past the five-second timeout fails with
/// `55P03`, answered `PartitionLockTimeout`, and commits nothing: no
/// partition remains, and once the lock is gone the same call succeeds
/// (ADR-0034 d11).
#[tokio::test]
async fn an_attach_that_waits_past_the_lock_timeout_answers_partition_lock_timeout() {
    if !splits().await {
        return;
    }
    let created = Mutex::new(Vec::new());
    let store = fresh_store(&created).await;
    let owner = owner_role(&store).await;
    let tenant = Uuid::from_u128(0xA000_0000 + 240);
    let mut holder = owner_conn(&store).await;
    // SHARE UPDATE EXCLUSIVE conflicts with the attach's own lock on the
    // parent and not with the AccessShareLock LIKE takes, so the wait is the
    // attach's.
    let mut held = holder.begin().await.expect("begin");
    held.execute("LOCK TABLE memories IN SHARE UPDATE EXCLUSIVE MODE")
        .await
        .expect("a second owner connection holds a conflicting lock");
    let started = std::time::Instant::now();
    let err = store
        .create_tenant_partitions(tenant)
        .await
        .expect_err("the attach waits past its lock timeout");
    assert_eq!(err, StoreError::PartitionLockTimeout);
    assert!(
        started.elapsed() >= std::time::Duration::from_secs(5),
        "it waited the timeout: {:?}",
        started.elapsed()
    );
    held.rollback().await.expect("release the lock");
    assert_eq!(
        partition_fence(&mut holder, &partition_of(tenant), &owner).await,
        None,
        "the refused DDL committed nothing"
    );
    store
        .create_tenant_partitions(tenant)
        .await
        .expect("with the lock gone the same call succeeds");
    drop(holder);
    drop_dbs(&created).await;
}

/// The attach clones `memories`' foreign keys, so it takes
/// `ShareRowExclusiveLock` on `journal` and then `tenants`; a serving
/// transaction shaped as a genesis commit, `tenants` then `journal`, meets
/// it in a deadlock, which the detector breaks by aborting the attach, the
/// side that waited first. The port answers that `40P01` as it answers a
/// lock timeout, retryable, and commits nothing; the serving transaction
/// commits (ADR-0034 d11).
#[tokio::test]
async fn an_attach_the_deadlock_detector_aborts_answers_partition_lock_timeout() {
    if !splits().await {
        return;
    }
    let created = Mutex::new(Vec::new());
    let store = fresh_store(&created).await;
    let owner = owner_role(&store).await;
    let tenant = Uuid::from_u128(0xA000_0000 + 245);
    let mut serving = store.pool().acquire().await.expect("serving connection");
    let mut genesis = serving.begin().await.expect("begin");
    genesis
        .execute("LOCK TABLE tenants IN ROW EXCLUSIVE MODE")
        .await
        .expect("the serving transaction takes the lock its tenants insert takes");
    let ddl = tokio::spawn({
        let store = store.clone();
        async move { store.create_tenant_partitions(tenant).await }
    });
    // The attach holds `journal` and waits on `tenants`.
    let mut waiting = false;
    for _ in 0..100 {
        waiting = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM pg_locks \
                             WHERE relation = 'tenants'::regclass AND NOT granted)",
        )
        .fetch_one(store.pool())
        .await
        .expect("pg_locks");
        if waiting {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    assert!(waiting, "control: the attach waits on tenants");
    genesis
        .execute("LOCK TABLE journal IN ROW EXCLUSIVE MODE")
        .await
        .expect("the serving transaction takes journal once the detector aborts the attach");
    genesis
        .commit()
        .await
        .expect("the serving transaction commits");
    let err = ddl
        .await
        .expect("the DDL task")
        .expect_err("the detector aborts the attach");
    assert_eq!(err, StoreError::PartitionLockTimeout);
    drop(serving);
    let mut conn = owner_conn(&store).await;
    assert_eq!(
        partition_fence(&mut conn, &partition_of(tenant), &owner).await,
        None,
        "the aborted DDL committed nothing"
    );
    drop(conn);
    drop_dbs(&created).await;
}

/// The partition DDL's owner connection is opened for the call alone:
/// once `create_tenant_partitions` returns, `pg_stat_activity` shows no
/// connection of the owner role (ADR-0034 d4, d8).
#[tokio::test]
async fn pg_stat_activity_shows_no_owner_connection_after_the_partition_ddl() {
    if !splits().await {
        return;
    }
    let created = Mutex::new(Vec::new());
    let store = fresh_store(&created).await;
    let owner = owner_role(&store).await;
    store
        .create_tenant_partitions(Uuid::from_u128(0xA000_0000 + 250))
        .await
        .expect("the partition");
    // A closed connection's backend exits just after the client leaves.
    let mut open = -1_i64;
    for _ in 0..50 {
        open = sqlx::query_scalar(
            "SELECT count(*) FROM pg_stat_activity \
              WHERE datname = current_database() AND usename = $1",
        )
        .bind(&owner)
        .fetch_one(store.pool())
        .await
        .expect("pg_stat_activity");
        if open == 0 {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    assert_eq!(open, 0, "no owner connection outlives the partition DDL");
    drop_dbs(&created).await;
}

/// The migrations mark no function `LEAKPROOF`: only a superuser can, and
/// the owner that runs them is not one, so an FTS read scans its tenant's
/// partition under row security (ADR-0034 d13).
#[tokio::test]
async fn the_migrations_create_no_function_marked_leakproof() {
    if !splits().await {
        return;
    }
    let created = Mutex::new(Vec::new());
    let store = fresh_store(&created).await;
    let marked: Vec<String> = sqlx::query_scalar(
        "SELECT p.oid::regprocedure::text FROM pg_proc p \
          WHERE p.pronamespace = 'public'::regnamespace AND p.proleakproof \
            AND NOT EXISTS (SELECT 1 FROM pg_depend d WHERE d.classid = 'pg_proc'::regclass \
                             AND d.objid = p.oid AND d.deptype = 'e')",
    )
    .fetch_all(store.pool())
    .await
    .expect("the leakproof functions");
    assert_eq!(marked, Vec::<String>::new());
    drop_dbs(&created).await;
}

// ---------------------------------------------------------------------------
// Connections (ADR-0031 d7, d8, d10): migration 0012's connector-key
// credential, connect codes, connections and their tokens
// ---------------------------------------------------------------------------

/// Runs `statement` over the serving login with `oml.tenant_id` set to
/// `tenant`, in a transaction that commits; panics naming `what` on a
/// refusal.
async fn run_under(store: &PgStore, tenant: Uuid, statement: &str, what: &str) {
    let mut tx = store.pool().begin().await.expect("begin");
    sqlx::query("SELECT set_config('oml.tenant_id', $1, true)")
        .bind(tenant.to_string())
        .execute(&mut *tx)
        .await
        .expect("set tenant");
    sqlx::query(statement)
        .execute(&mut *tx)
        .await
        .unwrap_or_else(|e| panic!("{what}: {e}"));
    tx.commit().await.expect("commit");
}

/// Runs `statement` over the serving login under `tenant`, in a transaction
/// that rolls back; the refusal's SQLSTATE and constraint, or the rows it
/// changed.
async fn attempt_under(
    store: &PgStore,
    tenant: Uuid,
    statement: &str,
) -> Result<u64, (String, Option<String>)> {
    let mut tx = store.pool().begin().await.expect("begin");
    sqlx::query("SELECT set_config('oml.tenant_id', $1, true)")
        .bind(tenant.to_string())
        .execute(&mut *tx)
        .await
        .expect("set tenant");
    let result = sqlx::query(statement).execute(&mut *tx).await;
    tx.rollback().await.expect("rollback");
    match result {
        Ok(done) => Ok(done.rows_affected()),
        Err(e) => {
            let db = e
                .as_database_error()
                .unwrap_or_else(|| panic!("not a database error: {e}"));
            Err((
                db.code().map(|c| c.into_owned()).unwrap_or_default(),
                db.constraint().map(str::to_owned),
            ))
        }
    }
}

/// The hex of a 32-byte fixture digest, every byte `byte`.
fn digest_hex(byte: u8) -> String {
    hex::encode([byte; 32])
}

/// A connector key row: `credential` `connection` and no hash (ADR-0031 d7).
fn connector_key_sql(tenant: Uuid, key: Uuid) -> String {
    format!(
        "INSERT INTO api_keys (id, tenant_id, hash, credential, role, principal, issued_seq) \
         VALUES ('{key}', '{tenant}', NULL, 'connection', 'contributor', 'crew/claude-mobile', 1)"
    )
}

/// A live connect code of `key`, stored as the digest `byte` names (ADR-0031 d8).
fn connect_code_sql(tenant: Uuid, code: Uuid, key: Uuid, byte: u8) -> String {
    let digest = digest_hex(byte);
    format!(
        "INSERT INTO connect_codes (id, tenant_id, key_id, hash, issued_seq, expires_at) \
         VALUES ('{code}', '{tenant}', '{key}', decode('{digest}', 'hex'), 2, \
                 now() + interval '10 minutes')"
    )
}

/// A connection of `key` opened from `code` in `state`, its authorization
/// code stored as the digest `byte` names (ADR-0031 d10).
fn connection_sql(
    tenant: Uuid,
    connection: Uuid,
    key: Uuid,
    code: Uuid,
    state: &str,
    byte: u8,
) -> String {
    let digest = digest_hex(byte);
    let challenge = "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM";
    format!(
        "INSERT INTO oauth_connections (id, tenant_id, key_id, code_id, client_id, client_kind, \
         client_metadata_digest, redirect_uri, redirect_uri_sent, resource, code_challenge, \
         auth_code_hash, auth_code_expires_at, state, created_at) \
         VALUES ('{connection}', '{tenant}', '{key}', '{code}', \
                 'https://client.example/metadata.json', 'cimd', decode('{digest}', 'hex'), \
                 'https://client.example/callback', true, 'https://oml.example/mcp', \
                 '{challenge}', decode('{digest}', 'hex'), now() + interval '1 minute', \
                 '{state}', now())"
    )
}

/// A token of `connection` of `kind`, stored as the digest `byte` names.
fn token_sql(tenant: Uuid, connection: Uuid, kind: &str, byte: u8) -> String {
    let digest = digest_hex(byte);
    format!(
        "INSERT INTO oauth_tokens (hash, tenant_id, connection_id, kind, expires_at, created_at) \
         VALUES (decode('{digest}', 'hex'), '{tenant}', '{connection}', '{kind}', \
                 now() + interval '1 hour', now())"
    )
}

/// A migrated store with one tenant, seeded from `seed`, holding a connector
/// key; the store, the tenant and the key.
async fn connector_rig(created: &Mutex<Vec<String>>, seed: u64) -> (PgStore, Uuid, Uuid) {
    let store = fresh_store(created).await;
    let mut rig = ChainRig::new(seed);
    rig.seed_chain(&store, 0).await;
    let key = Uuid::from_u128(0xC0DE_0000 + u128::from(seed));
    run_under(
        &store,
        rig.tenant_id,
        &connector_key_sql(rig.tenant_id, key),
        "a connector key row",
    )
    .await;
    (store, rig.tenant_id, key)
}

/// A connector key is stored with `credential` `connection` and no hash; a
/// connector key row holding a hash is refused, and a bearer key, which the
/// adapter's fold writes with its hash, cannot turn connector while it holds
/// one (ADR-0031 d7; postgres-schema.md api_keys).
#[tokio::test]
async fn a_connector_key_row_has_no_hash_and_a_bearer_key_row_holding_its_hash_cannot_turn_connector()
 {
    if !splits().await {
        return;
    }
    let created = Mutex::new(Vec::new());
    let (store, tenant, connector) = connector_rig(&created, 120).await;
    let mut rig = ChainRig::new(121);
    rig.seed_chain(&store, 0).await;
    let bearer = key_record(
        rig.tenant_id,
        Uuid::from_u128(0xB0B1),
        Role::Contributor,
        None,
    );
    rig.issue_key(&store, bearer.clone()).await;

    let mut tx = store.pool().begin().await.expect("begin");
    sqlx::query("SELECT set_config('oml.tenant_id', $1, true)")
        .bind(tenant.to_string())
        .execute(&mut *tx)
        .await
        .expect("set tenant");
    let (credential, hashed): (String, bool) =
        sqlx::query_as("SELECT credential, hash IS NOT NULL FROM api_keys WHERE id = $1")
            .bind(connector)
            .fetch_one(&mut *tx)
            .await
            .expect("the connector key row");
    tx.rollback().await.expect("rollback");
    assert_eq!(
        (credential.as_str(), hashed),
        ("connection", false),
        "a connector key is stored with no hash"
    );

    let hashed_connector = format!(
        "INSERT INTO api_keys (id, tenant_id, hash, credential, role, principal, issued_seq) \
         VALUES ('{}', '{tenant}', decode('{}', 'hex'), 'connection', 'contributor', 'crew/x', 1)",
        Uuid::from_u128(0xC0DE_0F00),
        digest_hex(0x77)
    );
    assert_eq!(
        attempt_under(&store, tenant, &hashed_connector).await,
        Err((
            "23514".to_owned(),
            Some("api_keys_connector_has_no_hash".to_owned())
        )),
        "a connector key row holding a hash is refused"
    );

    let mut tx = store.pool().begin().await.expect("begin");
    sqlx::query("SELECT set_config('oml.tenant_id', $1, true)")
        .bind(rig.tenant_id.to_string())
        .execute(&mut *tx)
        .await
        .expect("set tenant");
    let (credential, hashed): (String, bool) =
        sqlx::query_as("SELECT credential, hash IS NOT NULL FROM api_keys WHERE id = $1")
            .bind(bearer.key_id)
            .fetch_one(&mut *tx)
            .await
            .expect("the bearer key row");
    tx.rollback().await.expect("rollback");
    assert_eq!(
        (credential.as_str(), hashed),
        ("bearer", true),
        "the fold writes an issued key as a bearer key with its hash"
    );
    let turn = format!(
        "UPDATE api_keys SET credential = 'connection' WHERE id = '{}'",
        bearer.key_id
    );
    assert_eq!(
        attempt_under(&store, rig.tenant_id, &turn).await,
        Err((
            "23514".to_owned(),
            Some("api_keys_connector_has_no_hash".to_owned())
        )),
        "a bearer key holding its hash cannot turn connector"
    );
    drop_dbs(&created).await;
}

/// `connect_codes_live` holds one unredeemed, unvoided code per key: a
/// second live code is refused, and a voided or a redeemed code no longer
/// counts (ADR-0031 d8).
#[tokio::test]
async fn a_key_holds_at_most_one_live_connect_code() {
    if !splits().await {
        return;
    }
    let created = Mutex::new(Vec::new());
    let (store, tenant, key) = connector_rig(&created, 122).await;
    let [first, second, third] = [0xC1, 0xC2, 0xC3].map(Uuid::from_u128);
    run_under(
        &store,
        tenant,
        &connect_code_sql(tenant, first, key, 0x01),
        "the first code",
    )
    .await;
    assert_eq!(
        attempt_under(&store, tenant, &connect_code_sql(tenant, second, key, 0x02)).await,
        Err(("23505".to_owned(), Some("connect_codes_live".to_owned()))),
        "a second live code of one key is refused"
    );
    run_under(
        &store,
        tenant,
        &format!("UPDATE connect_codes SET voided_seq = 3 WHERE id = '{first}'"),
        "void the first code",
    )
    .await;
    run_under(
        &store,
        tenant,
        &connect_code_sql(tenant, second, key, 0x02),
        "a code beside a voided one",
    )
    .await;
    run_under(
        &store,
        tenant,
        &format!("UPDATE connect_codes SET redeemed_at = now() WHERE id = '{second}'"),
        "redeem the second code",
    )
    .await;
    run_under(
        &store,
        tenant,
        &connect_code_sql(tenant, third, key, 0x03),
        "a code beside a redeemed one",
    )
    .await;
    drop_dbs(&created).await;
}

/// `oauth_connections_open` holds one open connection per key: a second
/// open connection is refused, an authorized one beside it is not, and a
/// revoked connection no longer counts (ADR-0031 d7).
#[tokio::test]
async fn a_key_holds_at_most_one_open_connection() {
    if !splits().await {
        return;
    }
    let created = Mutex::new(Vec::new());
    let (store, tenant, key) = connector_rig(&created, 123).await;
    let [code_a, code_b] = [0xCA, 0xCB].map(Uuid::from_u128);
    let [conn_a, conn_b] = [0xEA, 0xEB].map(Uuid::from_u128);
    for (code, byte) in [(code_a, 0x0A), (code_b, 0x0B)] {
        run_under(
            &store,
            tenant,
            &connect_code_sql(tenant, code, key, byte),
            "a code",
        )
        .await;
        run_under(
            &store,
            tenant,
            &format!("UPDATE connect_codes SET redeemed_at = now() WHERE id = '{code}'"),
            "redeem it",
        )
        .await;
    }
    run_under(
        &store,
        tenant,
        &connection_sql(tenant, conn_a, key, code_a, "open", 0x1A),
        "the first open connection",
    )
    .await;
    assert_eq!(
        attempt_under(
            &store,
            tenant,
            &connection_sql(tenant, conn_b, key, code_b, "open", 0x1B)
        )
        .await,
        Err((
            "23505".to_owned(),
            Some("oauth_connections_open".to_owned())
        )),
        "a second open connection of one key is refused"
    );
    run_under(
        &store,
        tenant,
        &connection_sql(tenant, conn_b, key, code_b, "authorized", 0x1B),
        "an authorized connection beside the open one",
    )
    .await;
    run_under(
        &store,
        tenant,
        &format!(
            "UPDATE oauth_connections SET state = 'revoked', revoked_seq = 4, \
             revoked_cause = 'replaced' WHERE id = '{conn_a}'"
        ),
        "revoke the first",
    )
    .await;
    run_under(
        &store,
        tenant,
        &format!("UPDATE oauth_connections SET state = 'open' WHERE id = '{conn_b}'"),
        "open the second once the first is revoked",
    )
    .await;
    drop_dbs(&created).await;
}

/// Rows of `connect_codes`, `oauth_connections` and `oauth_tokens` the
/// serving login sees with `oml.tenant_id` set to `tenant` and
/// `oml.api_key_hash` to `digest`, each when given.
async fn visible_connection_rows(
    store: &PgStore,
    tenant: Option<Uuid>,
    digest: Option<u8>,
) -> (i64, i64, i64) {
    let mut tx = store.pool().begin().await.expect("begin");
    if let Some(tenant) = tenant {
        sqlx::query("SELECT set_config('oml.tenant_id', $1, true)")
            .bind(tenant.to_string())
            .execute(&mut *tx)
            .await
            .expect("set tenant");
    }
    if let Some(byte) = digest {
        sqlx::query("SELECT set_config('oml.api_key_hash', $1, true)")
            .bind(digest_hex(byte))
            .execute(&mut *tx)
            .await
            .expect("set digest");
    }
    let counts = sqlx::query_as(
        "SELECT (SELECT count(*) FROM connect_codes), (SELECT count(*) FROM oauth_connections), \
                (SELECT count(*) FROM oauth_tokens)",
    )
    .fetch_one(&mut *tx)
    .await
    .expect("counts");
    tx.rollback().await.expect("rollback");
    counts
}

/// A tenant's connect code, connection and token are invisible to another
/// tenant's session and to a session with no tenant, and another tenant's
/// row cannot reference them: the reference is refused as one to no row is
/// (postgres-schema.md connections, "Keys into tenant tables").
#[tokio::test]
async fn a_connection_row_of_one_tenant_is_invisible_to_another_tenants_session() {
    if !splits().await {
        return;
    }
    let created = Mutex::new(Vec::new());
    let (store, a, key_a) = connector_rig(&created, 124).await;
    let (code_a, conn_a) = (Uuid::from_u128(0xCA4), Uuid::from_u128(0xEA4));
    run_under(
        &store,
        a,
        &connect_code_sql(a, code_a, key_a, 0x24),
        "A's code",
    )
    .await;
    run_under(
        &store,
        a,
        &connection_sql(a, conn_a, key_a, code_a, "open", 0x25),
        "A's connection",
    )
    .await;
    run_under(
        &store,
        a,
        &token_sql(a, conn_a, "access", 0x26),
        "A's token",
    )
    .await;
    let mut rig_b = ChainRig::new(125);
    rig_b.seed_chain(&store, 0).await;
    let b = rig_b.tenant_id;
    let key_b = Uuid::from_u128(0xC0DE_0B25);
    run_under(&store, b, &connector_key_sql(b, key_b), "B's connector key").await;

    let flags: Vec<(String, bool, bool)> = sqlx::query(
        "SELECT relname::text, relrowsecurity, relforcerowsecurity FROM pg_class \
         WHERE relname IN ('connect_codes', 'oauth_connections', 'oauth_tokens') ORDER BY relname",
    )
    .fetch_all(store.pool())
    .await
    .expect("table flags")
    .iter()
    .map(|r| (r.get(0), r.get(1), r.get(2)))
    .collect();
    assert_eq!(
        flags,
        vec![
            ("connect_codes".to_owned(), true, true),
            ("oauth_connections".to_owned(), true, true),
            ("oauth_tokens".to_owned(), true, true),
        ],
        "row-level security is enabled and forced on the three tables"
    );
    assert_eq!(
        visible_connection_rows(&store, Some(a), None).await,
        (1, 1, 1),
        "the owning tenant sees its rows"
    );
    assert_eq!(
        visible_connection_rows(&store, Some(b), None).await,
        (0, 0, 0),
        "another tenant sees none"
    );
    assert_eq!(
        visible_connection_rows(&store, None, None).await,
        (0, 0, 0),
        "no tenant context sees none"
    );

    let to_a = attempt_under(
        &store,
        b,
        &connection_sql(b, Uuid::from_u128(0xEB4), key_b, code_a, "authorized", 0x27),
    )
    .await;
    let to_none = attempt_under(
        &store,
        b,
        &connection_sql(
            b,
            Uuid::from_u128(0xEB4),
            key_b,
            Uuid::from_u128(0x0BAD_C0DE),
            "authorized",
            0x27,
        ),
    )
    .await;
    assert_eq!(
        to_a,
        Err((
            "23503".to_owned(),
            Some("oauth_connections_code_id_fkey".to_owned())
        )),
        "B's connection naming A's code is refused by the tenant-scoped key"
    );
    assert_eq!(to_a, to_none, "as one naming no code is");
    let token_to_a = attempt_under(&store, b, &token_sql(b, conn_a, "access", 0x28)).await;
    let token_to_none = attempt_under(
        &store,
        b,
        &token_sql(b, Uuid::from_u128(0x0BAD_E000), "access", 0x28),
    )
    .await;
    assert_eq!(
        token_to_a,
        Err((
            "23503".to_owned(),
            Some("oauth_tokens_connection_id_fkey".to_owned())
        )),
        "B's token naming A's connection is refused by the tenant-scoped key"
    );
    assert_eq!(token_to_a, token_to_none, "as one naming no connection is");
    drop_dbs(&created).await;
}

/// Another tenant's code naming a key whose own tenant holds a live code on
/// it is refused exactly as one naming a key no row holds: `connect_codes_live`
/// leads with `tenant_id`, so its unique check never sees the other tenant's
/// code (postgres-schema.md connections, "Keys into tenant tables").
#[tokio::test]
async fn a_code_naming_another_tenants_key_with_a_live_code_is_refused_as_one_naming_no_key_is() {
    if !splits().await {
        return;
    }
    let created = Mutex::new(Vec::new());
    let (store, a, key_a) = connector_rig(&created, 127).await;
    run_under(
        &store,
        a,
        &connect_code_sql(a, Uuid::from_u128(0xCA7), key_a, 0x30),
        "A's live code",
    )
    .await;
    let mut rig_b = ChainRig::new(128);
    rig_b.seed_chain(&store, 0).await;
    let b = rig_b.tenant_id;

    let to_a = attempt_under(
        &store,
        b,
        &connect_code_sql(b, Uuid::from_u128(0xCB7), key_a, 0x31),
    )
    .await;
    let to_none = attempt_under(
        &store,
        b,
        &connect_code_sql(
            b,
            Uuid::from_u128(0xCB7),
            Uuid::from_u128(0x0BAD_0127),
            0x31,
        ),
    )
    .await;
    assert_eq!(
        to_a,
        Err((
            "23503".to_owned(),
            Some("connect_codes_tenant_id_key_id_fkey".to_owned())
        )),
        "B's code naming A's key is refused by the tenant-scoped key, not by A's live code"
    );
    assert_eq!(to_a, to_none, "as one naming no key is");
    drop_dbs(&created).await;
}

/// Another tenant's open connection naming a key whose own tenant holds an
/// open connection on it is refused exactly as one naming a key no row holds:
/// `oauth_connections_open` leads with `tenant_id`, so its unique check never
/// sees the other tenant's connection (postgres-schema.md connections, "Keys
/// into tenant tables").
#[tokio::test]
async fn an_open_connection_naming_another_tenants_key_with_an_open_connection_is_refused_as_one_naming_no_key_is()
 {
    if !splits().await {
        return;
    }
    let created = Mutex::new(Vec::new());
    let (store, a, key_a) = connector_rig(&created, 129).await;
    let code_a = Uuid::from_u128(0xCA9);
    run_under(
        &store,
        a,
        &connect_code_sql(a, code_a, key_a, 0x32),
        "A's code",
    )
    .await;
    run_under(
        &store,
        a,
        &connection_sql(a, Uuid::from_u128(0xEA9), key_a, code_a, "open", 0x33),
        "A's open connection",
    )
    .await;
    let mut rig_b = ChainRig::new(130);
    rig_b.seed_chain(&store, 0).await;
    let b = rig_b.tenant_id;
    let key_b = Uuid::from_u128(0xC0DE_0B30);
    run_under(&store, b, &connector_key_sql(b, key_b), "B's connector key").await;
    let code_b = Uuid::from_u128(0xCB9);
    run_under(
        &store,
        b,
        &connect_code_sql(b, code_b, key_b, 0x34),
        "B's code",
    )
    .await;

    let to_a = attempt_under(
        &store,
        b,
        &connection_sql(b, Uuid::from_u128(0xEB9), key_a, code_b, "open", 0x35),
    )
    .await;
    let to_none = attempt_under(
        &store,
        b,
        &connection_sql(
            b,
            Uuid::from_u128(0xEB9),
            Uuid::from_u128(0x0BAD_0129),
            code_b,
            "open",
            0x35,
        ),
    )
    .await;
    assert_eq!(
        to_a,
        Err((
            "23503".to_owned(),
            Some("oauth_connections_tenant_id_key_id_fkey".to_owned())
        )),
        "B's open connection naming A's key is refused by the tenant-scoped key, not by A's open connection"
    );
    assert_eq!(to_a, to_none, "as one naming no key is");
    drop_dbs(&created).await;
}

/// Before the tenant is known, a session that sets `oml.api_key_hash` to a
/// code's, an authorization code's or a token's digest sees exactly the row
/// that digest names, through the key_resolution form 0001 gave
/// `api_keys.hash`, and a digest no row holds shows nothing
/// (postgres-schema.md connections).
#[tokio::test]
async fn a_digest_lookup_with_no_tenant_sees_exactly_the_row_its_digest_names() {
    if !splits().await {
        return;
    }
    let created = Mutex::new(Vec::new());
    let (store, t, key) = connector_rig(&created, 126).await;
    let (code, conn) = (Uuid::from_u128(0xCA6), Uuid::from_u128(0xEA6));
    run_under(&store, t, &connect_code_sql(t, code, key, 0x61), "a code").await;
    run_under(
        &store,
        t,
        &connection_sql(t, conn, key, code, "authorized", 0x62),
        "a connection",
    )
    .await;
    run_under(&store, t, &token_sql(t, conn, "refresh", 0x63), "a token").await;
    assert_eq!(
        visible_connection_rows(&store, None, Some(0x61)).await,
        (1, 0, 0),
        "the code's digest finds the code alone"
    );
    assert_eq!(
        visible_connection_rows(&store, None, Some(0x62)).await,
        (0, 1, 0),
        "the authorization code's digest finds the connection alone"
    );
    assert_eq!(
        visible_connection_rows(&store, None, Some(0x63)).await,
        (0, 0, 1),
        "the token's digest finds the token alone"
    );
    assert_eq!(
        visible_connection_rows(&store, None, Some(0x64)).await,
        (0, 0, 0),
        "a digest no row holds finds nothing"
    );
    drop_dbs(&created).await;
}

/// Every `api_keys` row of a database at the v0.3 schema, 0001–0009
/// applied, tenant keys, a revoked key and a provider-level operator key
/// among them, reads as a bearer key with its hash after 0012, and a row
/// written since names its credential: the column keeps no default
/// (ADR-0031 d7; postgres-schema.md api_keys).
#[tokio::test]
async fn a_migrated_v0_3_database_keeps_every_key_as_a_bearer_key() {
    if !splits().await {
        return;
    }
    let created = Mutex::new(Vec::new());
    let (db, mut conn) = schema_through(&created, 9).await;
    let tenant = Uuid::from_u128(0xA03);
    let keys = [
        (
            Uuid::from_u128(0xD031),
            Some(tenant),
            "admin",
            false,
            0x31_u8,
        ),
        (Uuid::from_u128(0xD032), Some(tenant), "writer", false, 0x32),
        (Uuid::from_u128(0xD033), Some(tenant), "reader", true, 0x33),
        (Uuid::from_u128(0xD034), None, "operator", false, 0x34),
    ];
    let mut tx = conn.begin().await.expect("begin");
    sqlx::query("ALTER TABLE api_keys NO FORCE ROW LEVEL SECURITY")
        .execute(&mut *tx)
        .await
        .expect("the owner lifts FORCE to write the operator key");
    sqlx::query("SELECT set_config('oml.tenant_id', $1, true)")
        .bind(tenant.to_string())
        .execute(&mut *tx)
        .await
        .expect("set tenant");
    sqlx::query("INSERT INTO tenants (id, name) VALUES ($1, 'v03')")
        .bind(tenant)
        .execute(&mut *tx)
        .await
        .expect("tenant");
    for (id, key_tenant, role, revoked, byte) in keys {
        sqlx::query(
            "INSERT INTO api_keys (id, tenant_id, hash, role, principal, issued_seq, revoked_at) \
             VALUES ($1, $2, $3, $4, 'v03/key', 1, CASE WHEN $5 THEN now() END)",
        )
        .bind(id)
        .bind(key_tenant)
        .bind(vec![byte; 32])
        .bind(role)
        .bind(revoked)
        .execute(&mut *tx)
        .await
        .expect("a v0.3 key row");
    }
    sqlx::query("ALTER TABLE api_keys FORCE ROW LEVEL SECURITY")
        .execute(&mut *tx)
        .await
        .expect("restore FORCE");
    tx.commit().await.expect("commit the v0.3 rows");

    for migration in MIGRATOR.iter().filter(|m| m.version > 9) {
        conn.apply(migration)
            .await
            .expect("the later migrations apply");
    }

    let mut tx = conn.begin().await.expect("begin");
    sqlx::query("ALTER TABLE api_keys NO FORCE ROW LEVEL SECURITY")
        .execute(&mut *tx)
        .await
        .expect("the owner lifts FORCE to read every row");
    let rows: Vec<(Uuid, String, Option<Vec<u8>>)> =
        sqlx::query_as("SELECT id, credential, hash FROM api_keys ORDER BY id")
            .fetch_all(&mut *tx)
            .await
            .expect("the migrated keys");
    tx.rollback().await.expect("rollback");
    let expected: Vec<(Uuid, String, Option<Vec<u8>>)> = keys
        .iter()
        .map(|&(id, _, _, _, byte)| (id, "bearer".to_owned(), Some(vec![byte; 32])))
        .collect();
    assert_eq!(rows, expected, "every key is a bearer key with its hash");

    let mut tx = conn.begin().await.expect("begin");
    sqlx::query("SELECT set_config('oml.tenant_id', $1, true)")
        .bind(tenant.to_string())
        .execute(&mut *tx)
        .await
        .expect("set tenant");
    let unnamed = sqlx::query(
        "INSERT INTO api_keys (id, tenant_id, hash, role, principal, issued_seq) \
         VALUES ($1, $2, $3, 'writer', 'v03/new', 2)",
    )
    .bind(Uuid::from_u128(0xD035))
    .bind(tenant)
    .bind(vec![0x35_u8; 32])
    .execute(&mut *tx)
    .await;
    tx.rollback().await.expect("rollback");
    assert_eq!(
        refused_code(unnamed, "a key row that names no credential"),
        "23502",
        "the credential column keeps no default"
    );
    drop(conn);
    let _ = db;
    drop_dbs(&created).await;
}

// ---------------------------------------------------------------------------
// The provider tenant's OAuth state (ADR-0031 d5, d9): migration 0013's
// client cache and authorization-request rows
// ---------------------------------------------------------------------------

/// An `oauth_clients` row of `kind` for `client_id`, written with `tenant_id`
/// `tenant` (ADR-0031 d5).
fn oauth_client_sql(tenant: Uuid, client_id: &str, kind: &str) -> String {
    let digest = digest_hex(0x51);
    format!(
        "INSERT INTO oauth_clients (client_id, tenant_id, kind, client_name, redirect_uris, \
         metadata_digest, fetched_at, created_at) \
         VALUES ('{client_id}', '{tenant}', '{kind}', 'Claude', \
                 ARRAY['https://claude.ai/api/mcp/auth_callback'], decode('{digest}', 'hex'), \
                 now(), now())"
    )
}

/// An `oauth_authorizations` row written with `tenant_id` `tenant`, its
/// handle stored as the digest `byte` names, holding the verified code's id,
/// tenant and key (ADR-0031 d9).
fn authorization_sql(
    tenant: Uuid,
    id: Uuid,
    byte: u8,
    code: Uuid,
    code_tenant: Uuid,
    key: Uuid,
) -> String {
    let handle = digest_hex(byte);
    let metadata = digest_hex(0x52);
    let challenge = "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM";
    format!(
        "INSERT INTO oauth_authorizations (id, tenant_id, handle_hash, client_id, client_kind, \
         metadata_digest, redirect_uri, redirect_uri_sent, code_challenge, state, expires_at, \
         code_id, code_tenant_id, key_id) \
         VALUES ('{id}', '{tenant}', decode('{handle}', 'hex'), \
                 'https://client.example/metadata.json', 'cimd', decode('{metadata}', 'hex'), \
                 'https://client.example/callback', true, '{challenge}', 'xyz', \
                 now() + interval '10 minutes', '{code}', '{code_tenant}', '{key}')"
    )
}

/// An `oauth_clients` row whose `tenant_id` is not the reserved provider
/// tenant is refused: under the provider tenant's session by its row
/// security, and under the named tenant's own session by the column's check,
/// so no tenant's session can place a client in its own tenant (ADR-0031 d5;
/// postgres-schema.md connections).
#[tokio::test]
async fn an_oauth_clients_row_outside_the_provider_tenant_is_refused() {
    if !splits().await {
        return;
    }
    let created = Mutex::new(Vec::new());
    let store = fresh_store(&created).await;
    let mut rig = ChainRig::new(130);
    rig.seed_chain(&store, 0).await;
    let tenant = rig.tenant_id;

    run_under(
        &store,
        PROVIDER_TENANT,
        &oauth_client_sql(
            PROVIDER_TENANT,
            "https://client.example/metadata.json",
            "cimd",
        ),
        "a provider tenant's client",
    )
    .await;
    let outside = oauth_client_sql(tenant, "https://other.example/metadata.json", "cimd");
    assert_eq!(
        attempt_under(&store, PROVIDER_TENANT, &outside).await,
        Err(("42501".to_owned(), None)),
        "the provider tenant's session cannot write another tenant's client row"
    );
    assert_eq!(
        attempt_under(&store, tenant, &outside).await,
        Err((
            "23514".to_owned(),
            Some("oauth_clients_provider_tenant".to_owned())
        )),
        "a tenant's own session cannot write a client row into its tenant"
    );
    drop_dbs(&created).await;
}

/// An `oauth_authorizations` row whose `tenant_id` is not the reserved
/// provider tenant is refused by the column's check, even under the named
/// tenant's own session (ADR-0031 d9; postgres-schema.md connections).
#[tokio::test]
async fn an_oauth_authorizations_row_outside_the_provider_tenant_is_refused() {
    if !splits().await {
        return;
    }
    let created = Mutex::new(Vec::new());
    let (store, tenant, key) = connector_rig(&created, 131).await;
    let code = Uuid::from_u128(0xCA31);
    let outside = authorization_sql(tenant, Uuid::from_u128(0xA031), 0x31, code, tenant, key);
    assert_eq!(
        attempt_under(&store, tenant, &outside).await,
        Err((
            "23514".to_owned(),
            Some("oauth_authorizations_provider_tenant".to_owned())
        )),
        "a tenant's own session cannot write an authorization row into its tenant"
    );
    drop_dbs(&created).await;
}

/// Rows of `oauth_authorizations` holding the handle digest `byte` names
/// that the serving login sees with `oml.tenant_id` set to `tenant` and
/// `oml.api_key_hash` to that digest, each when asked.
async fn authorizations_found(
    store: &PgStore,
    tenant: Option<Uuid>,
    byte: u8,
    digest_set: bool,
) -> i64 {
    let mut tx = store.pool().begin().await.expect("begin");
    if let Some(tenant) = tenant {
        sqlx::query("SELECT set_config('oml.tenant_id', $1, true)")
            .bind(tenant.to_string())
            .execute(&mut *tx)
            .await
            .expect("set tenant");
    }
    if digest_set {
        sqlx::query("SELECT set_config('oml.api_key_hash', $1, true)")
            .bind(digest_hex(byte))
            .execute(&mut *tx)
            .await
            .expect("set digest");
    }
    let (found,): (i64,) = sqlx::query_as(
        "SELECT count(*) FROM oauth_authorizations WHERE handle_hash = decode($1, 'hex')",
    )
    .bind(digest_hex(byte))
    .fetch_one(&mut *tx)
    .await
    .expect("count");
    tx.rollback().await.expect("rollback");
    found
}

/// An authorization row is found by its handle digest under the provider
/// tenant's session, and by no other: not the code's own tenant's, not a
/// session with no tenant, and not the pre-tenant digest lookup, which this
/// table does not answer (ADR-0031 d9; postgres-schema.md connections).
#[tokio::test]
async fn an_authorization_row_is_found_by_its_handle_digest_only_under_the_provider_tenant() {
    if !splits().await {
        return;
    }
    let created = Mutex::new(Vec::new());
    let (store, tenant, key) = connector_rig(&created, 132).await;
    let code = Uuid::from_u128(0xCA32);
    run_under(
        &store,
        PROVIDER_TENANT,
        &authorization_sql(
            PROVIDER_TENANT,
            Uuid::from_u128(0xA032),
            0x32,
            code,
            tenant,
            key,
        ),
        "an authorization row",
    )
    .await;

    let flags: Vec<(String, bool, bool)> = sqlx::query(
        "SELECT relname::text, relrowsecurity, relforcerowsecurity FROM pg_class \
         WHERE relname IN ('oauth_authorizations', 'oauth_clients') ORDER BY relname",
    )
    .fetch_all(store.pool())
    .await
    .expect("table flags")
    .iter()
    .map(|r| (r.get(0), r.get(1), r.get(2)))
    .collect();
    assert_eq!(
        flags,
        vec![
            ("oauth_authorizations".to_owned(), true, true),
            ("oauth_clients".to_owned(), true, true),
        ],
        "row-level security is enabled and forced on the provider tenant's two tables"
    );
    assert_eq!(
        authorizations_found(&store, Some(PROVIDER_TENANT), 0x32, false).await,
        1,
        "the provider tenant's session finds the row by its handle digest"
    );
    assert_eq!(
        authorizations_found(&store, Some(PROVIDER_TENANT), 0x33, false).await,
        0,
        "another handle's digest finds nothing"
    );
    assert_eq!(
        authorizations_found(&store, Some(tenant), 0x32, false).await,
        0,
        "the code's own tenant's session does not find it"
    );
    assert_eq!(
        authorizations_found(&store, None, 0x32, false).await,
        0,
        "a session with no tenant does not find it"
    );
    assert_eq!(
        authorizations_found(&store, None, 0x32, true).await,
        0,
        "the pre-tenant digest lookup does not find it"
    );
    drop_dbs(&created).await;
}

/// Deletes the authorization row whose handle digest `byte` names under
/// `tenant`'s session, in a transaction that commits; the code id, code
/// tenant and key each deleted row held.
async fn take_authorization(store: &PgStore, tenant: Uuid, byte: u8) -> Vec<(Uuid, Uuid, Uuid)> {
    let mut tx = store.pool().begin().await.expect("begin");
    sqlx::query("SELECT set_config('oml.tenant_id', $1, true)")
        .bind(tenant.to_string())
        .execute(&mut *tx)
        .await
        .expect("set tenant");
    let taken = sqlx::query_as(
        "DELETE FROM oauth_authorizations WHERE handle_hash = decode($1, 'hex') \
         RETURNING code_id, code_tenant_id, key_id",
    )
    .bind(digest_hex(byte))
    .fetch_all(&mut *tx)
    .await
    .expect("delete by handle");
    tx.commit().await.expect("commit");
    taken
}

/// A confirmation deletes its authorization row by handle under the provider
/// tenant and reads back the code's id, tenant and key; the first delete
/// returns them, a second finds no row, and a delete under the code's own
/// tenant consumes nothing (ADR-0031 d9; postgres-schema.md connections).
#[tokio::test]
async fn deleting_an_authorization_row_by_handle_returns_its_code_tenant_and_key_exactly_once() {
    if !splits().await {
        return;
    }
    let created = Mutex::new(Vec::new());
    let (store, tenant, key) = connector_rig(&created, 133).await;
    let code = Uuid::from_u128(0xCA33);
    run_under(
        &store,
        PROVIDER_TENANT,
        &authorization_sql(
            PROVIDER_TENANT,
            Uuid::from_u128(0xA033),
            0x34,
            code,
            tenant,
            key,
        ),
        "an authorization row",
    )
    .await;

    assert_eq!(
        take_authorization(&store, tenant, 0x34).await,
        Vec::new(),
        "the code's own tenant's session deletes nothing"
    );
    assert_eq!(
        take_authorization(&store, PROVIDER_TENANT, 0x34).await,
        vec![(code, tenant, key)],
        "the first delete returns the code, its tenant and its key"
    );
    assert_eq!(
        take_authorization(&store, PROVIDER_TENANT, 0x34).await,
        Vec::new(),
        "a second delete with the same handle finds no row"
    );
    drop_dbs(&created).await;
}

/// ADR-0044 d12: migration 0014 rewrites nothing and journals nothing; a key
/// issued before users folds as a tenant key, a workspace as a shared one
/// that is no user root, and a grant as covering its node's subtree, as
/// their journal events, which carry none of the new fields, say.
#[tokio::test]
async fn a_key_issued_before_users_folds_as_a_tenant_key() {
    if !splits().await {
        return;
    }
    let created = Mutex::new(Vec::new());
    let (db, mut conn) = schema_through(&created, 13).await;
    let tenant = Uuid::from_u128(0xA440);
    let (universe, crew, key, grant) = (
        Uuid::from_u128(0xB440),
        Uuid::from_u128(0xB441),
        Uuid::from_u128(0xD440),
        Uuid::from_u128(0xF440),
    );
    let mut tx = conn.begin().await.expect("begin");
    sqlx::query("SELECT set_config('oml.tenant_id', $1, true)")
        .bind(tenant.to_string())
        .execute(&mut *tx)
        .await
        .expect("set tenant");
    sqlx::query("INSERT INTO tenants (id, name) VALUES ($1, 'oml')")
        .bind(tenant)
        .execute(&mut *tx)
        .await
        .expect("tenant");
    // A deployment created before v0.5.2 may hold its root stored
    // `development`: the build derived the served status from parent_id and
    // never read the column, as the live deployment's root shows.
    for (w, parent, w_name) in [(universe, None, "universe"), (crew, Some(universe), "crew")] {
        sqlx::query(
            "INSERT INTO workareas (id, tenant_id, parent_id, name, path, status) \
             VALUES ($1, $2, $3, $4, text2ltree($5), 'development')",
        )
        .bind(w)
        .bind(tenant)
        .bind(parent)
        .bind(w_name)
        .bind(if parent.is_some() {
            "universe.crew"
        } else {
            "universe"
        })
        .execute(&mut *tx)
        .await
        .expect("a workspace before users");
    }
    sqlx::query(
        "INSERT INTO api_keys (id, tenant_id, hash, role, principal, held_by, issued_seq, \
         name, default_workarea_id, credential) \
         VALUES ($1, $2, $3, 'writer', 'crew/claude-mobile', 'agent', 3, 'claude-mobile', $4, \
         'bearer')",
    )
    .bind(key)
    .bind(tenant)
    .bind(Sha256Hash::digest(b"a key before users").0.to_vec())
    .bind(crew)
    .execute(&mut *tx)
    .await
    .expect("a key before users");
    sqlx::query(
        "INSERT INTO grants (id, tenant_id, key_id, role, workarea_node_id, epoch) \
         VALUES ($1, $2, $3, 'writer', $4, 4)",
    )
    .bind(grant)
    .bind(tenant)
    .bind(key)
    .bind(crew)
    .execute(&mut *tx)
    .await
    .expect("a grant before users");
    tx.commit().await.expect("commit the rows before users");
    let store = PgStore::connect(&serving_url(&db))
        .await
        .expect("connect")
        .with_owner_url(&owner_url(&db));
    store
        .migrate(&owner_url(&db))
        .await
        .expect("0014 applies over rows before users");

    let stored = store
        .key(tenant, key)
        .await
        .expect("read")
        .expect("the key");
    assert_eq!(stored.user, None, "a tenant key");
    let access = store
        .key_access(tenant, key)
        .await
        .expect("read")
        .expect("access");
    assert_eq!(access.grants.len(), 1);
    assert_eq!(access.grants[0].grant.covers, Covers::Subtree);
    for w in [universe, crew] {
        let row = store
            .workspace(tenant, w)
            .await
            .expect("read")
            .expect("the workspace");
        assert!(!row.user_root);
        assert_eq!(row.namespace, None, "shared");
    }
    assert_eq!(
        store
            .resolve_name(tenant, NamedKind::Workspace, &name("crew"))
            .await
            .expect("resolve"),
        Some(crew),
        "its name stays in the shared namespace"
    );
    let journal: i64 = sqlx::query_scalar("SELECT count(*) FROM journal")
        .fetch_one(&mut conn)
        .await
        .expect("count");
    assert_eq!(journal, 0, "the upgrade journals nothing");
    drop(conn);
    drop_dbs(&created).await;
}

/// The status v0.5.1 served for a node: derived from `parent_id`, the
/// universe root `protected` and every other node `development`, whatever
/// the column stored.
fn v0_5_1_served_status(parent: Option<Uuid>) -> &'static str {
    if parent.is_none() {
        "protected"
    } else {
        "development"
    }
}

/// A v0.5.1 database, migrated through 0016, whose roots and nodes hold the
/// stored status the column was given before 0017 read it — one root
/// `development`, as the live deployment's, one `protected` — upgrades
/// through 0017 to 0019: every migration applies, every root ends
/// `protected`, every other node keeps its status, the status each read
/// serves is the one v0.5.1 served, nothing is journalled, and a second
/// boot changes nothing (ADR-0009 d1; ADR-0046).
#[tokio::test]
async fn a_v0_5_1_database_whose_root_is_stored_development_upgrades_through_0017_serving_the_same_statuses()
 {
    if !splits().await {
        return;
    }
    let created = Mutex::new(Vec::new());
    let (db, mut conn) = schema_through(&created, 16).await;
    let mut nodes: Vec<(Uuid, Uuid, Option<Uuid>)> = Vec::new();
    for (n, root_status) in [(0_u128, "development"), (1, "committed")] {
        let tenant = Uuid::from_u128(0xA170 + n);
        let root = Uuid::from_u128(0xB170 + n * 16);
        let (crew, deeper) = (
            Uuid::from_u128(0xB171 + n * 16),
            Uuid::from_u128(0xB172 + n * 16),
        );
        let mut tx = conn.begin().await.expect("begin");
        sqlx::query("SELECT set_config('oml.tenant_id', $1, true)")
            .bind(tenant.to_string())
            .execute(&mut *tx)
            .await
            .expect("set tenant");
        sqlx::query("INSERT INTO tenants (id, name) VALUES ($1, $2)")
            .bind(tenant)
            .bind(format!("t{n}"))
            .execute(&mut *tx)
            .await
            .expect("tenant");
        for (w, parent, w_name, path, status) in [
            (root, None, "universe", "universe", root_status),
            (crew, Some(root), "crew", "universe.crew", "development"),
            (
                deeper,
                Some(crew),
                "deeper",
                "universe.crew.deeper",
                "development",
            ),
        ] {
            sqlx::query(
                "INSERT INTO workareas (id, tenant_id, parent_id, name, path, status) \
                 VALUES ($1, $2, $3, $4, text2ltree($5), $6)",
            )
            .bind(w)
            .bind(tenant)
            .bind(parent)
            .bind(w_name)
            .bind(path)
            .bind(status)
            .execute(&mut *tx)
            .await
            .expect("a workspace as v0.5.1 stored it");
            nodes.push((tenant, w, parent));
        }
        tx.commit().await.expect("commit");
    }
    let store = PgStore::connect(&serving_url(&db))
        .await
        .expect("connect")
        .with_owner_url(&owner_url(&db));
    let aligned = store
        .migrate(&owner_url(&db))
        .await
        .expect("0017 to 0019 apply over a v0.5.1 database");
    assert_eq!(aligned, 1, "only the root stored `development` is aligned");
    for (tenant, w, parent) in &nodes {
        let row = store
            .workspace(*tenant, *w)
            .await
            .expect("read")
            .expect("the workspace");
        assert_eq!(
            row.status.as_str(),
            v0_5_1_served_status(*parent),
            "{w} serves what v0.5.1 served"
        );
    }
    let journal: i64 = sqlx::query_scalar("SELECT count(*) FROM journal")
        .fetch_one(&mut conn)
        .await
        .expect("count");
    assert_eq!(journal, 0, "the upgrade journals nothing");
    let again = store
        .migrate(&owner_url(&db))
        .await
        .expect("a second boot migrates nothing");
    assert_eq!(again, 0, "a second boot aligns nothing");
    let applied: i64 =
        sqlx::query_scalar("SELECT max(version) FROM _sqlx_migrations WHERE success")
            .fetch_one(&mut conn)
            .await
            .expect("versions");
    // The ledger's highest version is read (ADR-0030 d14).
    assert_eq!(applied, 100, "every migration through 0100_proposer_person");
    drop(conn);
    drop_dbs(&created).await;
}

// ---------------------------------------------------------------------------
// Status-ladder proposals (migrations/0017_workarea_transitions.sql;
// ADR-0009 d1, d3)
// ---------------------------------------------------------------------------

/// Runs `sql` as the serving role in `tenant`'s context, binding the
/// transition `id`, the `workspace`, the proposer and the ratifier keys in
/// that order, and commits when it succeeds.
async fn transition_statement(
    store: &PgStore,
    tenant: Uuid,
    sql: &str,
    ids: [Option<Uuid>; 4],
) -> Result<sqlx::postgres::PgQueryResult, sqlx::Error> {
    let mut tx = store.pool().begin().await.expect("begin");
    sqlx::query("SELECT set_config('oml.tenant_id', $1, true)")
        .bind(tenant.to_string())
        .execute(&mut *tx)
        .await
        .expect("set tenant");
    let mut query = sqlx::query(sql).bind(tenant);
    for id in ids {
        query = query.bind(id);
    }
    let result = query.execute(&mut *tx).await;
    if result.is_ok() {
        tx.commit().await.expect("commit");
    }
    result
}

/// A proposal is one rung forward, a ratified row names its ratifier and
/// its event's seq, the ratifier is never the proposer, and the node and
/// keys it names are its own tenant's; the serving role inserts, ratifies
/// and reads a row under its tenant's row security, and another tenant
/// sees none (ADR-0009 d1, d3; ADR-0034 d3, d12).
#[tokio::test]
async fn the_schema_holds_a_transition_to_one_rung_forward_ratified_by_another_key_in_its_own_tenant()
 {
    if !splits().await {
        return;
    }
    let created = Mutex::new(Vec::new());
    let store = fresh_store(&created).await;
    let mut a = ChainRig::new(101);
    a.seed_chain(&store, 0).await;
    let t = a.tenant_id;
    let root = Uuid::from_u128(0xB1010);
    a.create_workspace(&store, workspace_record(t, root, None, "universe"))
        .await;
    let node = Uuid::from_u128(0xB1011);
    a.create_workspace(&store, workspace_record(t, node, Some(root), "procurement"))
        .await;
    let (proposer, ratifier) = (Uuid::from_u128(0xD1010), Uuid::from_u128(0xD1011));
    for key in [proposer, ratifier] {
        a.issue_key(&store, key_record(t, key, Role::Admin, None))
            .await;
    }
    let mut b = ChainRig::new(102);
    b.seed_chain(&store, 0).await;
    let theirs = Uuid::from_u128(0xB1020);
    b.create_workspace(
        &store,
        workspace_record(b.tenant_id, theirs, None, "universe"),
    )
    .await;

    // $1 tenant, $2 id, $3 workspace, $4 proposer, $5 ratifier.
    let row = |from: &str, to: &str, state: &str, ratified_seq: Option<i64>| {
        let ratified_seq = ratified_seq.map_or_else(|| "NULL".to_owned(), |s| s.to_string());
        format!(
            "INSERT INTO workspace_transitions (tenant_id, id, workspace_id, proposer_key_id, \
             ratifier_key_id, from_status, to_status, state, proposer_principal, proposed_seq, \
             ratified_seq) VALUES ($1, $2, $3, $4, $5, '{from}', '{to}', '{state}', 'p', 7, \
             {ratified_seq})"
        )
    };
    let pending = Uuid::from_u128(0xE1010);
    transition_statement(
        &store,
        t,
        &row("development", "protected", "pending", None),
        [Some(pending), Some(node), Some(proposer), None],
    )
    .await
    .expect("a pending proposal one rung forward");

    let refusals = [
        (
            "a skipped rung",
            row("development", "frozen", "pending", None),
            [
                Some(Uuid::from_u128(0xE1011)),
                Some(node),
                Some(proposer),
                None,
            ],
            "23514",
        ),
        (
            "a backward step",
            row("protected", "development", "pending", None),
            [
                Some(Uuid::from_u128(0xE1012)),
                Some(node),
                Some(proposer),
                None,
            ],
            "23514",
        ),
        (
            "a ratification by its proposer",
            row("development", "protected", "ratified", Some(8)),
            [
                Some(Uuid::from_u128(0xE1013)),
                Some(node),
                Some(proposer),
                Some(proposer),
            ],
            "23514",
        ),
        (
            "a ratified row with no ratifier",
            row("development", "protected", "ratified", Some(8)),
            [
                Some(Uuid::from_u128(0xE1014)),
                Some(node),
                Some(proposer),
                None,
            ],
            "23514",
        ),
        (
            "a ratified row with no seq",
            row("development", "protected", "ratified", None),
            [
                Some(Uuid::from_u128(0xE1015)),
                Some(node),
                Some(proposer),
                Some(ratifier),
            ],
            "23514",
        ),
        (
            "another tenant's node",
            row("development", "protected", "pending", None),
            [
                Some(Uuid::from_u128(0xE1016)),
                Some(theirs),
                Some(proposer),
                None,
            ],
            "23503",
        ),
    ];
    for (what, sql, ids, code) in refusals {
        assert_eq!(
            refused_code(transition_statement(&store, t, &sql, ids).await, what),
            code,
            "{what}"
        );
    }

    transition_statement(
        &store,
        t,
        "UPDATE workspace_transitions SET state = 'ratified', ratifier_key_id = $5, \
         ratified_seq = 9 WHERE tenant_id = $1 AND id = $2 AND workspace_id = $3 \
         AND proposer_key_id = $4",
        [Some(pending), Some(node), Some(proposer), Some(ratifier)],
    )
    .await
    .expect("the serving role ratifies a pending row");
    for (tenant, seen) in [(t, 1_i64), (b.tenant_id, 0)] {
        let mut tx = store.pool().begin().await.expect("begin");
        sqlx::query("SELECT set_config('oml.tenant_id', $1, true)")
            .bind(tenant.to_string())
            .execute(&mut *tx)
            .await
            .expect("set tenant");
        let n: i64 = sqlx::query_scalar("SELECT count(*) FROM workspace_transitions")
            .fetch_one(&mut *tx)
            .await
            .expect("count");
        assert_eq!(n, seen, "tenant {tenant} sees {seen}");
    }
    drop_dbs(&created).await;
}

/// The serving role's transition reads answer under the asking tenant's
/// row security: another tenant reads none of a tenant's proposals by id
/// or by node, and under its own context, or none, the table shows it no
/// row, while the owning tenant reads its own (ADR-0009 d3; ADR-0034 d3;
/// postgres-schema.md row-level security).
#[tokio::test]
async fn the_serving_role_reads_no_other_tenants_transitions() {
    if !splits().await {
        return;
    }
    let created = Mutex::new(Vec::new());
    let store = fresh_store(&created).await;
    let mut a = ChainRig::new(103);
    a.seed_chain(&store, 0).await;
    let t = a.tenant_id;
    let root = Uuid::from_u128(0xB1030);
    a.create_workspace(&store, workspace_record(t, root, None, "universe"))
        .await;
    let node = Uuid::from_u128(0xB1031);
    a.create_workspace(&store, workspace_record(t, node, Some(root), "procurement"))
        .await;
    let proposer = Uuid::from_u128(0xD1030);
    a.issue_key(&store, key_record(t, proposer, Role::Admin, None))
        .await;
    let mut proposal = pending_transition(
        t,
        Uuid::from_u128(0xE1030),
        node,
        WorkspaceStatus::Development,
        proposer,
    );
    a.propose_transition(&store, &mut proposal)
        .await
        .expect("proposal");
    let mut b = ChainRig::new(104);
    b.seed_chain(&store, 0).await;

    assert_eq!(
        store.transition(t, proposal.transition_id).await,
        Ok(Some(proposal.clone())),
        "the owning tenant reads its proposal"
    );
    assert_eq!(
        store.pending_transitions(t, node).await,
        Ok(vec![proposal.clone()]),
        "the owning tenant lists its proposal"
    );
    assert_eq!(
        store.transition(b.tenant_id, proposal.transition_id).await,
        Ok(None),
        "another tenant reads none by id"
    );
    assert_eq!(
        store.pending_transitions(b.tenant_id, node).await,
        Ok(Vec::new()),
        "another tenant lists none by node"
    );
    for (tenant, seen) in [(Some(t), 1_i64), (Some(b.tenant_id), 0), (None, 0)] {
        let mut tx = store.pool().begin().await.expect("begin");
        if let Some(tenant) = tenant {
            sqlx::query("SELECT set_config('oml.tenant_id', $1, true)")
                .bind(tenant.to_string())
                .execute(&mut *tx)
                .await
                .expect("set tenant");
        }
        let n: i64 = sqlx::query_scalar("SELECT count(*) FROM workspace_transitions")
            .fetch_one(&mut *tx)
            .await
            .expect("count");
        tx.rollback().await.expect("rollback");
        assert_eq!(n, seen, "under {tenant:?} the table shows {seen}");
    }
    drop_dbs(&created).await;
}

// ---------------------------------------------------------------------------
// The status ladder end to end over the serving role (ADR-0009 d3, d4)
// ---------------------------------------------------------------------------

type PgApp = App<PgStore, MemSigner, FixedClock, SeqIdGen, MarkerScanner>;

/// The use cases over `store`, signing with the committed test key.
fn app_over_pg(store: &PgStore) -> PgApp {
    App::new(
        store.clone(),
        MemSigner::new(oml_port_contracts::TEST_SEED),
        FixedClock::new(),
        SeqIdGen::new(),
        MarkerScanner::default(),
    )
}

/// A tenant bootstrapped through the use cases under `tenant_name`, its
/// first admin key named `root-admin` and held by `alice-admin`.
async fn bootstrap_pg(app: &PgApp, tenant_name: &str) -> oml_app::types::BootstrapResult {
    app.bootstrap_tenant(&BootstrapRequest {
        tenant_name: name(tenant_name),
        admin_key_name: name("root-admin"),
        admin_principal: "alice-admin".to_owned(),
    })
    .await
    .expect("bootstrap")
}

/// [`bootstrap_pg`] with its admin key linked to the person `alice`, as an
/// admin fix requires (ADR-0089, the operator's decision of 2026-11-19).
async fn person_bootstrap_pg(app: &PgApp, tenant_name: &str) -> oml_app::types::BootstrapResult {
    app.bootstrap_tenant_for(
        &BootstrapRequest {
            tenant_name: name(tenant_name),
            admin_key_name: name("root-admin"),
            admin_principal: "alice-admin".to_owned(),
        },
        Some(&oml_app::types::BootstrapPerson {
            user: name("alice"),
            email: oml_app::domain::web::Email::parse("alice@example.com").expect("an email"),
        }),
    )
    .await
    .expect("bootstrap")
}

/// `act` on `target` through the one surface that demotes or erases, the
/// admin fix act (ADR-0089 d16; #502); an erase shreds at once, since the
/// tenant has only ever had one admin person (ADR-0097 d4, d10).
async fn fix_pg(
    app: &PgApp,
    admin: &str,
    act: oml_app::types::FixAct,
    target: Uuid,
) -> Result<oml_app::types::FixRecord, AppError> {
    app.admin_fix(
        admin,
        &oml_app::app::FixRequest {
            act,
            target,
            reason: "ticket 41: the claim is wrong in production".to_owned(),
            body: None,
            title: None,
        },
    )
    .await
    .map(|o| o.fix().cloned().expect("a fix record"))
}

/// A workspace `child` under `parent`, created by `admin`; its id.
async fn workspace_pg(app: &PgApp, admin: &str, child: &str, parent: Uuid) -> Uuid {
    app.create_workspace(admin, &name(child), Some(parent.into()), None)
        .await
        .expect("create workspace")
        .workspace
        .workspace_id
}

/// A reviewer key used by `principal` with one reviewer grant on `node`.
async fn reviewer_pg(
    app: &PgApp,
    admin: &str,
    key_name: &str,
    principal: &str,
    node: Uuid,
) -> oml_app::types::IssuedKey {
    app.issue_key(
        admin,
        &oml_app::types::IssueKeyRequest {
            profile: None,
            role: Role::Reviewer,
            name: name(key_name),
            principal: principal.to_owned(),
            used_by: None,
            default_workspace: None,
            crew: None,
            connect_code: false,
            user: None,
            guardrail_scope: None,
            grants: vec![oml_app::types::GrantRequest {
                node: node.into(),
                role: Role::Reviewer,
                deny: Vec::new(),
                covers: oml_app::domain::access::Covers::Subtree,
                create: false,
            }],
            expiry: None,
            requests_per_minute: None,
            person: None,
            create_workspaces: Vec::new(),
            binding: None,
        },
    )
    .await
    .expect("issue a reviewer key")
}

/// [`reviewer_pg`] used by a person, which a link can make count as one
/// (ADR-0085 d16; ADR-0097 d12).
async fn linkable_reviewer_pg(
    app: &PgApp,
    admin: &str,
    key_name: &str,
    principal: &str,
    node: Uuid,
) -> oml_app::types::IssuedKey {
    app.issue_key(
        admin,
        &oml_app::types::IssueKeyRequest {
            profile: None,
            role: Role::Reviewer,
            name: name(key_name),
            principal: principal.to_owned(),
            used_by: Some(oml_app::domain::UsedBy::Person),
            default_workspace: None,
            crew: None,
            connect_code: false,
            user: None,
            guardrail_scope: None,
            grants: vec![oml_app::types::GrantRequest {
                node: node.into(),
                role: Role::Reviewer,
                deny: Vec::new(),
                covers: oml_app::domain::access::Covers::Subtree,
                create: false,
            }],
            expiry: None,
            requests_per_minute: None,
            person: None,
            create_workspaces: Vec::new(),
            binding: None,
        },
    )
    .await
    .expect("issue a reviewer key")
}

/// The stored state of transition `id` as the serving role reads it under
/// `tenant`'s row security: (state, ratifier, proposed seq, ratified seq).
async fn transition_row(
    store: &PgStore,
    tenant: Uuid,
    id: Uuid,
) -> Option<(String, Option<Uuid>, i64, Option<i64>)> {
    let mut tx = store.pool().begin().await.expect("begin");
    sqlx::query("SELECT set_config('oml.tenant_id', $1, true)")
        .bind(tenant.to_string())
        .execute(&mut *tx)
        .await
        .expect("set tenant");
    let row = sqlx::query_as(
        "SELECT state, ratifier_key_id, proposed_seq, ratified_seq \
           FROM workspace_transitions WHERE id = $1",
    )
    .bind(id)
    .fetch_optional(&mut *tx)
    .await
    .expect("the transition row");
    tx.rollback().await.expect("rollback");
    row
}

/// Propose then ratify through the use cases over the serving login: the
/// node's stored status moves to the proposal's `to`, the journal holds one
/// `workspace.status_proposed` signed by the proposer and one
/// `workspace.status_transition` signed by the ratifier, the row is ratified
/// at the second event's seq, the stored chain verifies, and another tenant
/// reads none of it under row security (ADR-0009 d3; ADR-0010 R2; ADR-0034
/// d3).
#[tokio::test]
async fn propose_then_ratify_through_the_serving_role_moves_status_and_journals_both_events_under_rls()
 {
    if !splits().await {
        return;
    }
    let created = Mutex::new(Vec::new());
    let store = fresh_store(&created).await;
    let app = app_over_pg(&store);
    let boot = bootstrap_pg(&app, "acme").await;
    let (t, admin) = (boot.tenant_id, boot.admin_key.value.clone());
    let crew = workspace_pg(&app, &admin, "crew", boot.root_workspace_id).await;
    let dora = linkable_reviewer_pg(&app, &admin, "dora-key", "dora", crew).await;
    // Dora's key counts as a person, as a ratification needs (ADR-0097
    // d12, d17).
    oml_port_contracts::federation::counted(&app, &admin, t, dora.key_id).await;
    let other = bootstrap_pg(&app, "globex").await;

    let proposal = app
        .propose_transition(&admin, crew.into(), WorkspaceStatus::Protected)
        .await
        .expect("the admin proposes");
    let pending = app
        .workspace_status(&admin, crew.into())
        .await
        .expect("the status read");
    assert_eq!(pending.status, WorkspaceStatus::Development);
    assert_eq!(
        pending
            .pending
            .iter()
            .map(|p| p.transition_id)
            .collect::<Vec<_>>(),
        vec![proposal.transition_id],
        "the proposal waits, the node unmoved"
    );
    let record = app
        .ratify_transition(&dora.value, crew.into(), proposal.transition_id)
        .await
        .expect("a second identity ratifies");
    assert_eq!(record.status, WorkspaceStatus::Protected);
    assert_eq!(
        store
            .workspace(t, crew)
            .await
            .expect("read")
            .expect("the node")
            .status,
        WorkspaceStatus::Protected,
        "the stored status moved"
    );
    assert!(
        store
            .pending_transitions(t, crew)
            .await
            .expect("read")
            .is_empty(),
        "nothing pending"
    );

    let events = store.events_range(t, 1, 1000).await.expect("the journal");
    let ladder: Vec<&SignedEnvelope> = events
        .iter()
        .filter(|e| e.envelope.event_type.starts_with("workspace.status_"))
        .collect();
    assert_eq!(ladder.len(), 2, "both events journalled");
    let (proposed, ratified) = (ladder[0], ladder[1]);
    assert_eq!(
        (
            proposed.envelope.event_type.as_str(),
            proposed.envelope.principal.as_str(),
            proposed.envelope.api_key_id,
        ),
        (
            event_types::WORKSPACE_STATUS_PROPOSED,
            "alice-admin",
            Some(boot.admin_key.key_id),
        )
    );
    assert_eq!(
        (
            ratified.envelope.event_type.as_str(),
            ratified.envelope.principal.as_str(),
            ratified.envelope.api_key_id,
        ),
        (
            event_types::WORKSPACE_STATUS_TRANSITION,
            "dora",
            Some(dora.key_id),
        )
    );
    assert_eq!(
        ratified.envelope.payload,
        json!({
            "workspace_id": crew.to_string(),
            "from": "development",
            "to": "protected",
            "transition_id": proposal.transition_id.to_string(),
            "proposed_by_key_id": boot.admin_key.key_id.to_string(),
            "ratified_by_key_id": dora.key_id.to_string(),
            "same_user": false,
            "policy_snapshot": { "k": 1, "required_roles": ["reviewer"] },
        })
    );
    assert_eq!(
        transition_row(&store, t, proposal.transition_id).await,
        Some((
            "ratified".to_owned(),
            Some(dora.key_id),
            i64::try_from(proposed.envelope.seq).expect("a seq"),
            Some(i64::try_from(ratified.envelope.seq).expect("a seq")),
        )),
        "the row is ratified at the transition's seq"
    );
    let keys = KeySet::new(vec![test_signing_key().verifying_key()]);
    let head = store
        .verify_stored_chain(t, &keys)
        .await
        .expect("the chain verifies");
    assert_eq!(head.seq, ratified.envelope.seq);

    // Another tenant reads none of it under row security.
    let theirs = other.tenant_id;
    assert_eq!(store.workspace(theirs, crew).await.expect("read"), None);
    assert_eq!(
        store.transition(theirs, proposal.transition_id).await,
        Ok(None)
    );
    assert_eq!(
        transition_row(&store, theirs, proposal.transition_id).await,
        None
    );
    assert!(
        store
            .events_range(theirs, 1, 1000)
            .await
            .expect("their journal")
            .iter()
            .all(|e| !e.envelope.event_type.starts_with("workspace.status_")),
        "their journal holds no ladder event"
    );
    drop_dbs(&created).await;
}

/// Every workspace of `tenant` stored `frozen` with a child that is not,
/// as `parent/child` names; the tree invariant holds when it is empty
/// (ADR-0009 d4).
async fn validated_over_unvalidated(store: &PgStore, tenant: Uuid) -> Vec<String> {
    let mut tx = store.pool().begin().await.expect("begin");
    sqlx::query("SELECT set_config('oml.tenant_id', $1, true)")
        .bind(tenant.to_string())
        .execute(&mut *tx)
        .await
        .expect("set tenant");
    let found = sqlx::query_scalar(
        "SELECT p.name::text || '/' || c.name::text FROM workspaces p \
           JOIN workspaces c ON c.tenant_id = p.tenant_id AND c.parent_id = p.id \
          WHERE p.tenant_id = $1 AND p.status = 'frozen' AND c.status <> 'frozen' \
          ORDER BY 1",
    )
    .bind(tenant)
    .fetch_all(&mut *tx)
    .await
    .expect("the invariant query");
    tx.rollback().await.expect("rollback");
    found
}

/// Whether `result` lost a race on the chain head, by seq or by
/// `prev_hash`, and may be retried as the HTTP transport answers it.
fn lost_the_head<T>(result: &Result<T, AppError>) -> bool {
    matches!(
        result,
        Err(AppError::Store(
            StoreError::SeqConflict { .. } | StoreError::PrevHashConflict { .. }
        ))
    )
}

/// A child create under a protected node and the ratification of that
/// node's proposal to `frozen` run as two tasks on the serving login,
/// each retrying a lost chain head: exactly one of them lands, the other is
/// refused by name (`workspace.frozen` for the create, `children_not_frozen`
/// for the ratification), and after both no frozen node has a child that
/// is not validated (ADR-0009 d4, d5; workspaces.md, ratification
/// re-checks).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_concurrent_child_create_and_a_validated_ratification_never_leave_a_validated_node_with_an_unvalidated_child()
 {
    if !splits().await {
        return;
    }
    let created = Mutex::new(Vec::new());
    let store = fresh_store(&created).await;
    let app = Arc::new(app_over_pg(&store));
    let boot = bootstrap_pg(&app, "acme").await;
    let (t, admin) = (boot.tenant_id, boot.admin_key.value.clone());
    let dora = linkable_reviewer_pg(&app, &admin, "dora-key", "dora", boot.root_workspace_id).await;
    // Dora's key counts as a person, as a ratification needs (ADR-0097
    // d12, d17).
    oml_port_contracts::federation::counted(&app, &admin, t, dora.key_id).await;

    let (mut created_won, mut ratified_won) = (0, 0);
    for round in 0..8 {
        let node = workspace_pg(
            &app,
            &admin,
            &format!("area-{round}"),
            boot.root_workspace_id,
        )
        .await;
        let to_committed = app
            .propose_transition(&admin, node.into(), WorkspaceStatus::Protected)
            .await
            .expect("propose protected");
        app.ratify_transition(&dora.value, node.into(), to_committed.transition_id)
            .await
            .expect("ratify committed");
        let to_validated = app
            .propose_transition(&admin, node.into(), WorkspaceStatus::Frozen)
            .await
            .expect("propose frozen with no child");

        let create = {
            let (app, admin) = (Arc::clone(&app), admin.clone());
            let child = name(&format!("child-{round}"));
            tokio::spawn(async move {
                loop {
                    let result = app
                        .create_workspace(&admin, &child, Some(node.into()), None)
                        .await;
                    if !lost_the_head(&result) {
                        return result.map(|c| c.workspace.workspace_id);
                    }
                }
            })
        };
        let ratify = {
            let (app, reviewer) = (Arc::clone(&app), dora.value.clone());
            let id = to_validated.transition_id;
            tokio::spawn(async move {
                loop {
                    let result = app.ratify_transition(&reviewer, node.into(), id).await;
                    if !lost_the_head(&result) {
                        return result.map(|w| w.status);
                    }
                }
            })
        };
        let (create, ratify) = (
            create.await.expect("the create task"),
            ratify.await.expect("the ratify task"),
        );

        match (&create, &ratify) {
            (Ok(_), Err(err)) => {
                assert!(
                    matches!(
                        err,
                        AppError::TransitionRefused {
                            reason: LadderRefusal::ChildrenNotFrozen,
                            ..
                        } | AppError::Store(StoreError::ChildrenNotFrozen { .. })
                    ),
                    "round {round}: the ratification after the child: {err:?}"
                );
                created_won += 1;
            }
            (Err(err), Ok(status)) => {
                assert_eq!(*status, WorkspaceStatus::Frozen);
                assert!(
                    matches!(
                        err,
                        AppError::WorkspaceFrozen {
                            op: FrozenOp::CreateChild,
                            ..
                        }
                    ),
                    "round {round}: the create after the ratification: {err:?}"
                );
                ratified_won += 1;
            }
            other => panic!("round {round}: exactly one lands, got {other:?}"),
        }
        assert_eq!(
            validated_over_unvalidated(&store, t).await,
            Vec::<String>::new(),
            "round {round}: no frozen node over an unvalidated child"
        );
    }
    println!("the create landed {created_won} times, the ratification {ratified_won}");
    let keys = KeySet::new(vec![test_signing_key().verifying_key()]);
    store
        .verify_stored_chain(t, &keys)
        .await
        .expect("the chain verifies after the races");
    drop_dbs(&created).await;
}

// ---------------------------------------------------------------------------
// claim_edges (0018): the keys, the checks, the fence and the grant
// ---------------------------------------------------------------------------

/// One tenant's two memories and two writer keys, under its `universe`, for
/// the claim-edge laws: the edge's endpoints and its proposer and ratifier.
struct EdgeTenant {
    rig: ChainRig,
    src: Uuid,
    dst: Uuid,
    proposer: Uuid,
    ratifier: Uuid,
}

/// Seeds `seed`'s chain with a `universe`, two keys and two held memories,
/// ids drawn from `base` so two tenants in one database never share one.
async fn edge_tenant(store: &PgStore, seed: u64, base: u128) -> EdgeTenant {
    let mut rig = ChainRig::new(seed);
    rig.seed_chain(store, 0).await;
    let root = Uuid::from_u128(base);
    rig.create_workspace(
        store,
        workspace_record(rig.tenant_id, root, None, "universe"),
    )
    .await;
    let (proposer, ratifier) = (Uuid::from_u128(base + 1), Uuid::from_u128(base + 2));
    for key in [proposer, ratifier] {
        rig.issue_key(
            store,
            key_record(rig.tenant_id, key, Role::Contributor, None),
        )
        .await;
    }
    let (src, dst) = (Uuid::from_u128(base + 3), Uuid::from_u128(base + 4));
    hold(store, &mut rig, root, src, proposer, false).await;
    hold(store, &mut rig, root, dst, proposer, false).await;
    EdgeTenant {
        rig,
        src,
        dst,
        proposer,
        ratifier,
    }
}

/// One `claim_edges` row as the serving login inserts it under `tenant`.
struct EdgeRow {
    id: Uuid,
    src: Uuid,
    dst: Uuid,
    state: &'static str,
    proposer: Uuid,
    ratifier: Option<Uuid>,
}

/// Inserts `edge` over the serving login under `tenant`, committed when
/// `commit` is set and rolled back otherwise; the refusal's SQLSTATE and
/// constraint, or the rows it inserted.
async fn edge_under(
    store: &PgStore,
    tenant: Uuid,
    edge: &EdgeRow,
    commit: bool,
) -> Result<u64, (String, Option<String>)> {
    let mut tx = store.pool().begin().await.expect("begin");
    sqlx::query("SELECT set_config('oml.tenant_id', $1, true)")
        .bind(tenant.to_string())
        .execute(&mut *tx)
        .await
        .expect("set tenant");
    let result = sqlx::query(
        "INSERT INTO claim_edges (id, tenant_id, src_artifact_id, dst_artifact_id, label, \
                                  state, proposer_key_id, ratifier_key_id) \
         VALUES ($1, $2, $3, $4, 'relates_to', $5, $6, $7)",
    )
    .bind(edge.id)
    .bind(tenant)
    .bind(edge.src)
    .bind(edge.dst)
    .bind(edge.state)
    .bind(edge.proposer)
    .bind(edge.ratifier)
    .execute(&mut *tx)
    .await;
    match result {
        Ok(done) => {
            if commit {
                tx.commit().await.expect("commit");
            } else {
                tx.rollback().await.expect("rollback");
            }
            Ok(done.rows_affected())
        }
        Err(e) => {
            let db = e
                .as_database_error()
                .unwrap_or_else(|| panic!("not a database error: {e}"));
            Err((
                db.code().map(|c| c.into_owned()).unwrap_or_default(),
                db.constraint().map(str::to_owned),
            ))
        }
    }
}

/// A pending edge between `t`'s two memories, proposed by its proposer.
fn pending_edge(t: &EdgeTenant, id: u128) -> EdgeRow {
    EdgeRow {
        id: Uuid::from_u128(id),
        src: t.src,
        dst: t.dst,
        state: "pending",
        proposer: t.proposer,
        ratifier: None,
    }
}

/// Under tenant A, a claim edge whose endpoint or key is tenant B's row is
/// refused as one naming no row is: `23503`, from the one constraint, so
/// the edge neither stores a cross-tenant id nor answers whether another
/// tenant holds one; tenant A's own rows are accepted. A foreign-key check
/// runs without row-level security, so each key carries `tenant_id`
/// (postgres-schema.md "Keys into tenant tables"; ADR-0034 d12, ADR-0008).
#[tokio::test]
async fn a_claim_edge_naming_tenant_bs_memory_is_refused_as_one_naming_no_memory() {
    if !splits().await {
        return;
    }
    let created = Mutex::new(Vec::new());
    let store = fresh_store(&created).await;
    let a = edge_tenant(&store, 300, 0x3000).await;
    let b = edge_tenant(&store, 301, 0x3100).await;
    let tenant = a.rig.tenant_id;
    let nothing = Uuid::from_u128(0x0BAD_0011);

    let own = EdgeRow {
        ratifier: Some(a.ratifier),
        state: "ratified",
        ..pending_edge(&a, 0x3E00)
    };
    assert_eq!(
        edge_under(&store, tenant, &own, false).await,
        Ok(1),
        "tenant A's own memories and keys are accepted"
    );

    type Point = fn(&mut EdgeRow, Uuid);
    let references: [(&str, Point, Uuid); 4] = [
        ("claim_edges_src_artifact_id_fkey", |e, v| e.src = v, b.src),
        ("claim_edges_dst_artifact_id_fkey", |e, v| e.dst = v, b.dst),
        (
            "claim_edges_proposer_key_id_fkey",
            |e, v| e.proposer = v,
            b.proposer,
        ),
        (
            "claim_edges_ratifier_key_id_fkey",
            |e, v| e.ratifier = Some(v),
            b.ratifier,
        ),
    ];
    for (constraint, point, foreign) in references {
        let mut random_row = EdgeRow {
            ratifier: Some(a.ratifier),
            state: "ratified",
            ..pending_edge(&a, 0x3E01)
        };
        point(&mut random_row, nothing);
        let mut foreign_row = EdgeRow {
            ratifier: Some(a.ratifier),
            state: "ratified",
            ..pending_edge(&a, 0x3E02)
        };
        point(&mut foreign_row, foreign);
        let random = edge_under(&store, tenant, &random_row, false).await;
        assert_eq!(
            random,
            Err(("23503".to_owned(), Some(constraint.to_owned()))),
            "{constraint}: an id no row holds is refused by the one constraint"
        );
        assert_eq!(
            edge_under(&store, tenant, &foreign_row, false).await,
            random,
            "{constraint}: tenant B's row is refused as an id no row holds is"
        );
    }
    drop_dbs(&created).await;
}

/// 0018 grants `claim_edges` SELECT, INSERT and UPDATE alone: nothing
/// deletes an edge, so the serving role's DELETE fails on privilege
/// (`42501`) while its insert, ratifying update and read succeed
/// (postgres-schema.md "Privileges"; ADR-0034 d3).
#[tokio::test]
async fn the_serving_role_is_refused_delete_on_claim_edges_by_privilege() {
    if !splits().await {
        return;
    }
    let created = Mutex::new(Vec::new());
    let store = fresh_store(&created).await;
    let a = edge_tenant(&store, 302, 0x3200).await;
    let tenant = a.rig.tenant_id;
    let edge = pending_edge(&a, 0x3E10);
    assert_eq!(edge_under(&store, tenant, &edge, true).await, Ok(1));

    let mut tx = store.pool().begin().await.expect("begin");
    sqlx::query("SELECT set_config('oml.tenant_id', $1, true)")
        .bind(tenant.to_string())
        .execute(&mut *tx)
        .await
        .expect("set tenant");
    let ratified = sqlx::query(
        "UPDATE claim_edges SET state = 'ratified', ratifier_key_id = $1 WHERE id = $2",
    )
    .bind(a.ratifier)
    .bind(edge.id)
    .execute(&mut *tx)
    .await
    .expect("the serving role ratifies an edge")
    .rows_affected();
    assert_eq!(ratified, 1);
    let read: i64 = sqlx::query_scalar("SELECT count(*) FROM claim_edges WHERE state = 'ratified'")
        .fetch_one(&mut *tx)
        .await
        .expect("the serving role reads its edges");
    assert_eq!(read, 1);
    let result = sqlx::query("DELETE FROM claim_edges WHERE id = $1")
        .bind(edge.id)
        .execute(&mut *tx)
        .await;
    assert_eq!(
        refused_code(result, "DELETE FROM claim_edges"),
        "42501",
        "the serving role is refused DELETE on claim_edges"
    );
    drop(tx);
    drop_dbs(&created).await;
}

/// `claim_edges` carries the FORCE `tenant_isolation` policy 0009 gave
/// `memories`: under tenant A's `oml.tenant_id`, or none, no row of tenant
/// B's shows, while tenant B reads its own (postgres-schema.md "Row-level
/// security"; security.md).
#[tokio::test]
async fn tenant_as_context_reads_none_of_tenant_bs_claim_edges() {
    if !splits().await {
        return;
    }
    let created = Mutex::new(Vec::new());
    let store = fresh_store(&created).await;
    let a = edge_tenant(&store, 304, 0x3400).await;
    let b = edge_tenant(&store, 305, 0x3500).await;
    assert_eq!(
        edge_under(&store, b.rig.tenant_id, &pending_edge(&b, 0x3E20), true).await,
        Ok(1)
    );

    let flags: (bool, bool) = sqlx::query_as(
        "SELECT relrowsecurity, relforcerowsecurity FROM pg_class WHERE relname = 'claim_edges'",
    )
    .fetch_one(store.pool())
    .await
    .expect("table flags");
    assert_eq!(flags, (true, true), "row security is enabled and forced");

    let mut seen = Vec::new();
    for tenant in [Some(a.rig.tenant_id), None, Some(b.rig.tenant_id)] {
        let mut tx = store.pool().begin().await.expect("begin");
        if let Some(tenant) = tenant {
            sqlx::query("SELECT set_config('oml.tenant_id', $1, true)")
                .bind(tenant.to_string())
                .execute(&mut *tx)
                .await
                .expect("set tenant");
        }
        let n: i64 = sqlx::query_scalar("SELECT count(*) FROM claim_edges")
            .fetch_one(&mut *tx)
            .await
            .expect("count");
        tx.rollback().await.expect("rollback");
        seen.push(n);
    }
    assert_eq!(
        seen,
        vec![0, 0, 1],
        "tenant A and no tenant read none of tenant B's edges; tenant B reads its own"
    );
    drop_dbs(&created).await;
}

/// The key-inequality CHECK is R2's cheap spelling on edges: a ratifier key
/// equal to the proposer key is refused (`23514`) by
/// `claim_edges_ratifier_is_not_proposer`; the principal rule is the
/// ratification transaction's (postgres-schema.md; ADR-0012).
#[tokio::test]
async fn a_claim_edge_whose_ratifier_is_its_proposer_is_refused_by_its_check() {
    if !splits().await {
        return;
    }
    let created = Mutex::new(Vec::new());
    let store = fresh_store(&created).await;
    let a = edge_tenant(&store, 306, 0x3600).await;
    let selfish = EdgeRow {
        state: "ratified",
        ratifier: Some(a.proposer),
        ..pending_edge(&a, 0x3E30)
    };
    assert_eq!(
        edge_under(&store, a.rig.tenant_id, &selfish, false).await,
        Err((
            "23514".to_owned(),
            Some("claim_edges_ratifier_is_not_proposer".to_owned())
        ))
    );
    drop_dbs(&created).await;
}

/// An edge is ratified exactly when it names a ratifier: a ratified row
/// without one, and a pending row with one, are refused (`23514`) by
/// `claim_edges_ratified_has_ratifier` (postgres-schema.md; ADR-0008).
#[tokio::test]
async fn a_ratified_claim_edge_without_a_ratifier_is_refused_by_its_check() {
    if !splits().await {
        return;
    }
    let created = Mutex::new(Vec::new());
    let store = fresh_store(&created).await;
    let a = edge_tenant(&store, 307, 0x3700).await;
    let refusal = Err((
        "23514".to_owned(),
        Some("claim_edges_ratified_has_ratifier".to_owned()),
    ));
    let unratified = EdgeRow {
        state: "ratified",
        ..pending_edge(&a, 0x3E40)
    };
    assert_eq!(
        edge_under(&store, a.rig.tenant_id, &unratified, false).await,
        refusal,
        "a ratified edge without a ratifier"
    );
    let premature = EdgeRow {
        ratifier: Some(a.ratifier),
        ..pending_edge(&a, 0x3E41)
    };
    assert_eq!(
        edge_under(&store, a.rig.tenant_id, &premature, false).await,
        refusal,
        "a pending edge with a ratifier"
    );
    drop_dbs(&created).await;
}

/// The planner's row estimate, as `EXPLAIN (FORMAT JSON)` gives it, for
/// `query` over the serving login under `tenant`, beside the rows it returns.
async fn estimate_under(store: &PgStore, tenant: Uuid, query: &str) -> (f64, i64) {
    let mut tx = store.pool().begin().await.expect("begin");
    sqlx::query("SELECT set_config('oml.tenant_id', $1, true)")
        .bind(tenant.to_string())
        .execute(&mut *tx)
        .await
        .expect("set tenant");
    let plan: Value = sqlx::query_scalar(&format!("EXPLAIN (FORMAT JSON) {query}"))
        .fetch_one(&mut *tx)
        .await
        .expect("explain");
    let rows: i64 = sqlx::query_scalar(&format!("SELECT count(*) FROM ({query}) q"))
        .fetch_one(&mut *tx)
        .await
        .expect("the rows");
    tx.rollback().await.expect("rollback");
    let estimated = plan[0]["Plan"]["Plan Rows"]
        .as_f64()
        .unwrap_or_else(|| panic!("no Plan Rows in {plan}"));
    (estimated, rows)
}

/// After the owner analyses `claim_edges`, each probe pair's estimate and
/// rows under `tenant`: another tenant's value first, an unused one second.
async fn edge_estimates(
    store: &PgStore,
    owner: &mut PgConnection,
    tenant: Uuid,
    probes: &[(String, String)],
) -> Vec<((f64, i64), (f64, i64))> {
    owner
        .execute("ANALYZE claim_edges")
        .await
        .expect("the owner analyses");
    let mut found = Vec::new();
    for (theirs, unused) in probes {
        found.push((
            estimate_under(store, tenant, theirs).await,
            estimate_under(store, tenant, unused).await,
        ));
    }
    found
}

/// Under tenant A, EXPLAIN estimates as many claim edges for a label only
/// tenant B's edges carry, and for one of tenant B's endpoints, as for a
/// label and an id no tenant holds: 0018 keeps no column statistics on
/// `claim_edges`, whose labels are tenant text, so the estimate cannot tell
/// tenant A whether another tenant uses an edge label (#134; ADR-0034 d1,
/// d11; spike 3's S3.4/estimate). The control restores the default target,
/// and the same estimates then differ.
#[tokio::test]
async fn under_tenant_a_explain_estimates_tenant_bs_edge_label_as_it_estimates_an_unused_one() {
    if !splits().await {
        return;
    }
    let created = Mutex::new(Vec::new());
    let store = fresh_store(&created).await;
    let a = edge_tenant(&store, 304, 0x3400).await;
    let b = edge_tenant(&store, 305, 0x3500).await;
    let mut owner = owner_conn(&store).await;
    // Each tenant holds as many edges, each under a label of its own, so the
    // default statistics, the control's, tell the two tenants' values apart.
    for (t, label) in [(&a, "own:relates_to"), (&b, "acme:merger_target")] {
        sqlx::query("SELECT set_config('oml.tenant_id', $1, false)")
            .bind(t.rig.tenant_id.to_string())
            .execute(&mut owner)
            .await
            .expect("the owner set to the tenant");
        sqlx::query(
            "INSERT INTO claim_edges (id, tenant_id, src_artifact_id, dst_artifact_id, label, \
                                      state, proposer_key_id, ratifier_key_id) \
             SELECT gen_random_uuid(), $1, $2, $3, $4, 'ratified', $5, $6 \
               FROM generate_series(1, 2000)",
        )
        .bind(t.rig.tenant_id)
        .bind(t.src)
        .bind(t.dst)
        .bind(label)
        .bind(t.proposer)
        .bind(t.ratifier)
        .execute(&mut owner)
        .await
        .expect("the tenant's edges");
    }

    let probes = [
        (
            "SELECT id FROM claim_edges \
              WHERE state = 'ratified' AND label = 'acme:merger_target'"
                .to_owned(),
            "SELECT id FROM claim_edges \
              WHERE state = 'ratified' AND label = 'zzz:unused_label'"
                .to_owned(),
        ),
        (
            format!(
                "SELECT id FROM claim_edges WHERE src_artifact_id = '{}'",
                b.src
            ),
            format!(
                "SELECT id FROM claim_edges WHERE src_artifact_id = '{}'",
                Uuid::from_u128(0x0BAD_0011)
            ),
        ),
    ];
    let tenant = a.rig.tenant_id;
    for ((theirs, unused), (query, _)) in edge_estimates(&store, &mut owner, tenant, &probes)
        .await
        .into_iter()
        .zip(&probes)
    {
        assert_eq!(
            theirs.1, 0,
            "tenant A reads none of tenant B's edges: {query}"
        );
        assert_eq!(
            theirs.0, unused.0,
            "under tenant A, {query} is estimated as an unused value is \
             (estimated, returned: {theirs:?} and {unused:?})"
        );
    }

    // Control: with the default statistics target the same estimates differ,
    // so the law above measures 0018's setting, not an empty table.
    for column in ["label", "src_artifact_id", "state", "tenant_id"] {
        owner
            .execute(
                format!("ALTER TABLE claim_edges ALTER COLUMN {column} SET STATISTICS -1").as_str(),
            )
            .await
            .expect("the owner restores the default target");
    }
    for ((theirs, unused), (query, _)) in edge_estimates(&store, &mut owner, tenant, &probes)
        .await
        .into_iter()
        .zip(&probes)
    {
        assert_ne!(
            theirs.0, unused.0,
            "control: with column statistics, {query} is estimated apart from an unused value"
        );
    }
    drop(owner);
    drop_dbs(&created).await;
}

// ---------------------------------------------------------------------------
// Stored search lexemes (migrations/0020_search.sql; ADR-0049 d12)
// ---------------------------------------------------------------------------

/// The bodies the stored-lexeme laws write: an identifier, inflected words,
/// a word repeated, and English stop words.
const LEXEME_BODIES: [&str; 5] = [
    "The hook lives in useInvoiceFilters.ts and deploys nightly",
    "prices rose and the price of aluminium rose again",
    "deploy deploy deploy the canary",
    "rollback the release with one command",
    "Q1-2027 delivery for quote AM-7741",
];

/// Holds and promotes `LEXEME_BODIES` on `wa` through `rig`, and holds one
/// more row there unpromoted; the promoted ids, then the held one.
async fn lexeme_rows(rig: &mut ChainRig, store: &PgStore, wa: Uuid) -> (Vec<Uuid>, Uuid) {
    let mut promoted = Vec::new();
    for (i, body) in LEXEME_BODIES.iter().enumerate() {
        let id = Uuid::from_u128(0xA20_0000 + i as u128);
        let m = held_memory(rig.tenant_id, wa, id, "rita", Uuid::from_u128(0xE5), body);
        oml_port_contracts::hold_and_promote(rig, store, m).await;
        promoted.push(id);
    }
    let held = Uuid::from_u128(0xA20_00FF);
    oml_port_contracts::hold(
        rig,
        store,
        held_memory(
            rig.tenant_id,
            wa,
            held,
            "rita",
            Uuid::from_u128(0xE5),
            "kubernetes ingress held for review",
        ),
    )
    .await
    .expect("hold");
    (promoted, held)
}

/// Whether every row of `tenant` holds `oml_search_vector(claim)` as its
/// stored `search_vector` and that vector's length as `search_len`, read by
/// the serving role under the tenant's row security; and how many rows.
async fn stored_lexemes_hold(store: &PgStore, tenant: Uuid) -> (bool, i64) {
    let mut tx = store.pool().begin().await.expect("begin");
    sqlx::query("SELECT set_config('oml.tenant_id', $1, true)")
        .bind(tenant.to_string())
        .execute(&mut *tx)
        .await
        .expect("tenant");
    let row: (Option<bool>, i64) = sqlx::query_as(
        "SELECT bool_and(search_vector = oml_search_vector(claim) \
                         AND search_len = length(search_vector)), count(*) \
           FROM memories WHERE tenant_id = $1",
    )
    .bind(tenant)
    .fetch_one(&mut *tx)
    .await
    .expect("stored lexemes");
    tx.commit().await.expect("commit");
    (row.0.unwrap_or(false), row.1)
}

/// Each version's search vector, `simple` and `english` over the claim with
/// its identifier parts, is set once when the row is written, with its
/// length beside it, and a write cannot store lexemes that are not its
/// claim's; no text index is kept on it or on the vocabulary, since under
/// row security none would serve the serving role (ADR-0049 d12; ADR-0034
/// d13; postgres-schema.md, search).
#[tokio::test]
async fn every_memory_versions_search_vector_is_set_once_by_its_write_and_no_index_the_serving_role_cannot_use_is_kept()
 {
    if !splits().await {
        return;
    }
    let created = Mutex::new(Vec::new());
    let store = fresh_search_store(&created).await;
    let mut rig = ChainRig::new(560);
    rig.seed_chain(&store, 0).await;
    let wa = Uuid::from_u128(0xE2);
    let (promoted, _) = lexeme_rows(&mut rig, &store, wa).await;
    assert_eq!(
        stored_lexemes_hold(&store, rig.tenant_id).await,
        (true, 6),
        "every version, held or promoted, stores its lexemes"
    );
    let mut tx = store.pool().begin().await.expect("begin");
    sqlx::query("SELECT set_config('oml.tenant_id', $1, true)")
        .bind(rig.tenant_id.to_string())
        .execute(&mut *tx)
        .await
        .expect("tenant");
    sqlx::query(
        "UPDATE memories SET search_vector = to_tsvector('simple', 'zebra'), search_len = 1 \
          WHERE tenant_id = $1 AND id = $2",
    )
    .bind(rig.tenant_id)
    .bind(promoted[0])
    .execute(&mut *tx)
    .await
    .expect("a write naming the lexemes");
    tx.commit().await.expect("commit");
    assert_eq!(
        stored_lexemes_hold(&store, rig.tenant_id).await,
        (true, 6),
        "the write stores its claim's lexemes, not the ones it named"
    );
    let mut owner = owner_conn(&store).await;
    let text_indexes: Vec<String> = sqlx::query_scalar(
        "SELECT c.relname::text FROM pg_index i JOIN pg_class c ON c.oid = i.indexrelid \
           JOIN pg_class t ON t.oid = i.indrelid \
          WHERE t.relname IN ('memories', 'search_vocabulary') \
            AND (pg_get_indexdef(i.indexrelid) LIKE '%search_vector%' \
                 OR pg_get_indexdef(i.indexrelid) LIKE '%gin_trgm_ops%') \
          ORDER BY 1",
    )
    .fetch_all(&mut owner)
    .await
    .expect("indexes");
    assert_eq!(text_indexes, Vec::<String>::new());
    drop(owner);
    drop_dbs(&created).await;
}

/// The `bm25` statement scores from the stored lexemes: its plan reads no
/// row's claim, so no query rebuilds a vector from text (ADR-0049 d12;
/// eval/bench/REPORT.md, latency).
#[tokio::test]
async fn the_bm25_statement_reads_the_stored_lexemes_and_never_a_rows_claim() {
    if !splits().await {
        return;
    }
    let created = Mutex::new(Vec::new());
    let store = fresh_search_store(&created).await;
    let mut rig = ChainRig::new(561);
    rig.seed_chain(&store, 0).await;
    let wa = Uuid::from_u128(0xE2);
    lexeme_rows(&mut rig, &store, wa).await;
    let mut tx = store.pool().begin().await.expect("begin");
    sqlx::query("SELECT set_config('oml.tenant_id', $1, true)")
        .bind(rig.tenant_id.to_string())
        .execute(&mut *tx)
        .await
        .expect("tenant");
    let plan: Vec<String> = sqlx::query_scalar(&format!(
        "EXPLAIN (VERBOSE, COSTS OFF) {}",
        oml_pg::bm25_sql()
    ))
    .bind(rig.tenant_id)
    .bind(vec![wa])
    .bind(vec!["memory", "derived_fact"])
    .bind(Vec::<Uuid>::new())
    .bind(Vec::<Uuid>::new())
    .bind("the prices of useInvoiceFilters")
    .bind(10_i64)
    .bind(false)
    .bind(i64::MIN)
    .fetch_all(&mut *tx)
    .await
    .expect("plan");
    tx.commit().await.expect("commit");
    let plan = plan.join("\n");
    assert!(plan.contains("search_vector"), "{plan}");
    // VERBOSE qualifies every column it reads (`m.claim`); an index's name
    // may hold the word.
    assert!(
        !plan.contains(".claim") && !plan.contains("(claim"),
        "no row's claim is read, so no vector is rebuilt: {plan}"
    );
    drop_dbs(&created).await;
}

/// The bm25 list of `query` over `wa`, with own held rows of `own`.
async fn bm25_list(
    store: &PgStore,
    tenant: Uuid,
    wa: Uuid,
    query: &str,
) -> Vec<(Uuid, f32, Vec<String>)> {
    store
        .retrieve(
            tenant,
            RetrieverKind::Bm25,
            &CandidateScope {
                reference: None,
                anchor: oml_app::types::AnchorFilter::default(),
                promoted_nodes: vec![wa],
                kinds: oml_app::types::HIT_KINDS.to_vec(),
                instructions: Vec::new(),
                counted_kinds: oml_app::types::HIT_KINDS.to_vec(),
                own_held: None,
                expired_at: None,
                as_of: None,
            },
            RetrievalQuery {
                query,
                match_mode: MatchMode::Any,
                k: 50,
                sparse: &[],
                window: None,
                within: &[],
            },
        )
        .await
        .expect("bm25")
        .candidates
        .into_iter()
        .map(|c| (c.memory_id, c.score, c.matched))
        .collect()
}

/// The vocabulary `did_you_mean` reads for `wa`, as the serving role sees
/// it under the tenant's row security: (word, rows) in word order.
async fn vocabulary(store: &PgStore, tenant: Uuid, wa: Uuid) -> Vec<(String, i32)> {
    let mut tx = store.pool().begin().await.expect("begin");
    sqlx::query("SELECT set_config('oml.tenant_id', $1, true)")
        .bind(tenant.to_string())
        .execute(&mut *tx)
        .await
        .expect("tenant");
    let words = sqlx::query_as(
        "SELECT word, rows FROM search_vocabulary \
          WHERE tenant_id = $1 AND workspace_id = $2 ORDER BY word COLLATE \"C\"",
    )
    .bind(tenant)
    .bind(wa)
    .fetch_all(&mut *tx)
    .await
    .expect("vocabulary");
    tx.commit().await.expect("commit");
    words
}

/// A database shaped like v0.5.4's, migrated through 0019 and holding
/// promoted and held memories, migrates through 0020: every row's lexemes
/// are stored, the vocabulary holds the words of the promoted tips alone,
/// nothing is journalled, and bm25 ranks as it does over the same rows
/// written after 0020 (ADR-0049 d12; upgrades.md).
#[tokio::test]
async fn a_v0_5_4_database_with_memories_migrates_through_0020_storing_every_rows_lexemes_and_ranking_as_a_fresh_one()
 {
    if !splits().await {
        return;
    }
    let created = Mutex::new(Vec::new());
    let (db, mut conn) = schema_through(&created, 19).await;
    let upgraded = PgStore::connect(&serving_url(&db))
        .await
        .expect("connect")
        .with_owner_url(&owner_url(&db));
    // Seeded at the full schema, its approval included, then copied in SQL
    // into the earlier schema, which keeps none (ADR-0091 d6); the twin.s
    // full schema is sent one.
    let (seed_db, seed) = seed_store(&created).await;
    let mut rig = ChainRig::new(562);
    rig.seed_chain(&seed, 0).await;
    let wa = Uuid::from_u128(0xE2);
    lexeme_rows(&mut rig, &seed, wa).await;
    seed_before_rename(&seed_db, &db, &upgraded).await;
    let journal_before: i64 = sqlx::query_scalar("SELECT count(*) FROM journal")
        .fetch_one(&mut conn)
        .await
        .expect("count");
    upgraded
        .migrate(&owner_url(&db))
        .await
        .expect("0020 applies over a v0.5.4 database");
    let upgraded = upgraded.with_search_probe().await.expect("probe");
    assert_eq!(
        stored_lexemes_hold(&upgraded, rig.tenant_id).await,
        (true, 6),
        "0020 stores every existing row's lexemes"
    );
    let journal_after: i64 = sqlx::query_scalar("SELECT count(*) FROM journal")
        .fetch_one(&mut conn)
        .await
        .expect("count");
    assert_eq!(
        journal_after, journal_before,
        "the upgrade journals nothing"
    );
    let applied: i64 =
        sqlx::query_scalar("SELECT max(version) FROM _sqlx_migrations WHERE success")
            .fetch_one(&mut conn)
            .await
            .expect("versions");
    // The ledger's highest version is read (ADR-0030 d14).
    assert_eq!(applied, 100, "every migration through 0100_proposer_person");
    drop(conn);

    let fresh = fresh_search_store(&created).await;
    let mut twin = ChainRig::new(562);
    twin.seed_chain(&fresh, 0).await;
    lexeme_rows(&mut twin, &fresh, wa).await;
    let words = vocabulary(&upgraded, rig.tenant_id, wa).await;
    assert!(
        !words.is_empty(),
        "0020 fills the vocabulary of existing rows"
    );
    assert!(
        !words.iter().any(|(w, _)| w == "kubernetes"),
        "a held row's words are not in the vocabulary: {words:?}"
    );
    assert_eq!(
        words,
        vocabulary(&fresh, twin.tenant_id, wa).await,
        "the backfilled vocabulary is the one the writes keep"
    );
    for query in [
        "price",
        "the prices of aluminium",
        "invoice filters",
        "deploy canary",
        "AM-7741",
        "zebra",
    ] {
        assert_eq!(
            bm25_list(&upgraded, rig.tenant_id, wa, query).await,
            bm25_list(&fresh, twin.tenant_id, wa, query).await,
            "{query}: the upgraded database ranks as a fresh one"
        );
    }
    drop_dbs(&created).await;
}

// ---------------------------------------------------------------------------
// Integer postings (migrations/0021_search_postings.sql; ADR-0052)
// ---------------------------------------------------------------------------

/// A fresh store whose `bm25_postings` prunes by `limits`.
async fn postings_store(created: &Mutex<Vec<String>>, limits: oml_pg::PruneLimits) -> PgStore {
    fresh_search_store(created).await.with_prune_limits(limits)
}

/// Forms above a share of 0.3 of the readable rows are pruned once the
/// query's readable postings pass a budget of 5, which the fixture's
/// frequent words do: the limits the pruning laws name.
const LAW_PRUNING: oml_pg::PruneLimits = oml_pg::PruneLimits {
    frequent_share: 0.3,
    posting_budget: 5,
};

/// The same share with a budget the fixture's postings fit.
const LAW_FITTING: oml_pg::PruneLimits = oml_pg::PruneLimits {
    frequent_share: 0.3,
    posting_budget: 1_000,
};

/// The postings laws of `oml-port-contracts` against the real store, each
/// with the limits its doc names (ADR-0052 d12).
#[tokio::test]
async fn bm25_postings_contract_laws() {
    if !splits().await {
        return;
    }
    let created = Mutex::new(Vec::new());
    oml_port_contracts::bm25_postings_ranks_as_bm25_does_when_nothing_is_pruned(
        &postings_store(&created, oml_pg::PruneLimits::NONE).await,
    )
    .await;
    oml_port_contracts::bm25_postings_ranks_as_bm25_does_when_a_readable_row_has_expired(
        &postings_store(&created, oml_pg::PruneLimits::NONE).await,
    )
    .await;
    oml_port_contracts::a_pruned_list_scores_each_of_its_rows_as_bm25_does(
        &postings_store(&created, LAW_PRUNING).await,
    )
    .await;
    oml_port_contracts::which_words_are_pruned_depends_on_the_readable_rows_alone(
        &postings_store(&created, LAW_PRUNING).await,
    )
    .await;
    oml_port_contracts::a_query_of_only_frequent_words_is_answered_by_the_scan_and_says_so(
        &postings_store(&created, LAW_PRUNING).await,
    )
    .await;
    oml_port_contracts::a_pruned_list_is_bm25s_over_the_rows_its_unpruned_words_reach(
        &postings_store(&created, LAW_PRUNING).await,
    )
    .await;
    oml_port_contracts::a_scope_whose_postings_fit_the_budget_is_read_whole(
        &postings_store(&created, LAW_FITTING).await,
    )
    .await;
    for limits in [
        oml_pg::PruneLimits::NONE,
        LAW_PRUNING,
        oml_pg::PruneLimits::SERVED,
    ] {
        oml_port_contracts::a_word_only_unreadable_rows_hold_is_answered_as_a_word_no_row_holds(
            &postings_store(&created, limits).await,
        )
        .await;
    }
    // The scope and no-leak laws, with pruning that bites on their fixture.
    oml_port_contracts::a_retriever_never_returns_a_row_outside_the_scope(
        &postings_store(&created, LAW_PRUNING).await,
    )
    .await;
    oml_port_contracts::a_row_outside_the_scope_never_changes_a_candidates_score(|| {
        postings_store(&created, LAW_PRUNING)
    })
    .await;
    drop_dbs(&created).await;
}

/// `oml_token_id` in SQL and [`oml_pg::token_id`] give every lexeme the same
/// id, ASCII, accented, CJK, an identifier part and the empty string alike
/// (ADR-0052 d2, d12).
#[tokio::test]
async fn oml_token_id_in_sql_equals_the_adapters() {
    if !splits().await {
        return;
    }
    let created = Mutex::new(Vec::new());
    let store = fresh_search_store(&created).await;
    let lexemes = [
        "",
        "a",
        "billing",
        "deploy",
        "useinvoicefilters",
        "am-7741",
        "café",
        "naïve",
        "東京",
        "ünïcødé",
        "x'y",
        "back\\slash",
    ];
    for lexeme in lexemes {
        let sql: i64 = sqlx::query_scalar("SELECT oml_token_id($1)")
            .bind(lexeme)
            .fetch_one(store.pool())
            .await
            .expect("oml_token_id");
        assert_eq!(sql, oml_pg::token_id(lexeme), "{lexeme:?}");
    }
    drop_dbs(&created).await;
}

/// `oml_similar_keys` and `oml_similar_words` in SQL and
/// `oml_domain::similar` give every text the same words and keys, so a
/// write's keys meet the stored ones (ADR-0050 d17).
#[tokio::test]
async fn similar_keys_computed_in_sql_equal_the_cores() {
    if !splits().await {
        return;
    }
    let created = Mutex::new(Vec::new());
    let store = fresh_search_store(&created).await;
    let texts = [
        "",
        "--- !!!",
        "ok",
        "Port 8080, not 8081.",
        "Production deploys run only on Tuesday and Thursday between 10:00 and 12:00 CET; \
         outside that window a deploy needs the on-call lead's approval.",
        "Use `pnpm`, not NPM: v0.5.7 — ok? Grüße aus Köln, 東京 and naïve café.",
        "UPPER lower MiXeD\ttabs\nnew lines  and \u{a0}no-break spaces",
        "x'y back\\slash under_score dash-ed dot.ted",
        "yes yes yes yes yes yes yes yes yes yes yes",
    ];
    for text in texts {
        let words: Vec<String> = sqlx::query_scalar("SELECT oml_similar_words($1)")
            .bind(text)
            .fetch_one(store.pool())
            .await
            .expect("oml_similar_words");
        assert_eq!(words, oml_app::domain::similar::words(text), "{text:?}");
        let mut sql: Vec<(i16, i64)> = sqlx::query_as("SELECT band, key FROM oml_similar_keys($1)")
            .bind(text)
            .fetch_all(store.pool())
            .await
            .expect("oml_similar_keys");
        sql.sort_unstable();
        let mut core = oml_app::domain::similar::Fingerprint::of(text).stored_keys();
        core.sort_unstable();
        assert_eq!(sql, core, "{text:?}");
    }
    drop_dbs(&created).await;
}

/// What the postings and counts of `tenant` hold, read as the owner under
/// the tenant's row security: per memory, its postings' (state, count); per
/// (workspace, memory kind, token), the count row; per (workspace, memory
/// kind), the row count and summed length.
type Postings = (
    BTreeMap<Uuid, (i16, i64)>,
    BTreeMap<(Uuid, i16, i64), i32>,
    BTreeMap<(Uuid, i16), (i32, i64, i64)>,
);

async fn postings_of(store: &PgStore, tenant: Uuid) -> Postings {
    let mut owner = owner_conn(store).await;
    let mut tx = owner.begin().await.expect("begin");
    sqlx::query("SELECT set_config('oml.tenant_id', $1, true)")
        .bind(tenant.to_string())
        .execute(&mut *tx)
        .await
        .expect("tenant");
    let per_memory: Vec<(Uuid, i16, i64)> = sqlx::query_as(
        "SELECT memory_id, max(state), count(*) FROM search_postings \
          WHERE tenant_id = $1 GROUP BY memory_id HAVING min(state) = max(state)",
    )
    .bind(tenant)
    .fetch_all(&mut *tx)
    .await
    .expect("postings");
    let mixed: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM (SELECT memory_id FROM search_postings WHERE tenant_id = $1 \
          GROUP BY memory_id HAVING min(state) <> max(state)) x",
    )
    .bind(tenant)
    .fetch_one(&mut *tx)
    .await
    .expect("mixed");
    assert_eq!(mixed, 0, "a version's postings share one state");
    let terms: Vec<(Uuid, i16, i64, i32)> = sqlx::query_as(
        "SELECT workspace_id, memory_kind, token_id, rows FROM search_term_rows \
          WHERE tenant_id = $1 AND kind = 1",
    )
    .bind(tenant)
    .fetch_all(&mut *tx)
    .await
    .expect("term rows");
    let areas: Vec<(Uuid, i16, i32, i64, i64)> = sqlx::query_as(
        "SELECT workspace_id, memory_kind, rows, total_len, units FROM search_workspace_rows \
          WHERE tenant_id = $1 AND kind = 1",
    )
    .bind(tenant)
    .fetch_all(&mut *tx)
    .await
    .expect("workspace rows");
    tx.commit().await.expect("commit");
    (
        per_memory
            .into_iter()
            .map(|(m, s, n)| (m, (s, n)))
            .collect(),
        terms
            .into_iter()
            .map(|(w, k, t, n)| ((w, k, t), n))
            .collect(),
        areas
            .into_iter()
            .map(|(w, k, n, l, u)| ((w, k), (n, l, u)))
            .collect(),
    )
}

/// The counts recomputed from the postings and the versions: what the
/// trigger's counts must equal (ADR-0052 d5).
async fn counts_from_postings(
    store: &PgStore,
    tenant: Uuid,
) -> (
    BTreeMap<(Uuid, i16, i64), i32>,
    BTreeMap<(Uuid, i16), (i32, i64, i64)>,
) {
    let mut owner = owner_conn(store).await;
    let mut tx = owner.begin().await.expect("begin");
    sqlx::query("SELECT set_config('oml.tenant_id', $1, true)")
        .bind(tenant.to_string())
        .execute(&mut *tx)
        .await
        .expect("tenant");
    let terms: Vec<(Uuid, i16, i64, i32)> = sqlx::query_as(
        "SELECT workspace_id, memory_kind, token_id, count(DISTINCT memory_id)::int4 \
           FROM search_postings WHERE tenant_id = $1 AND kind = 1 AND state = 1 \
          GROUP BY 1, 2, 3",
    )
    .bind(tenant)
    .fetch_all(&mut *tx)
    .await
    .expect("terms");
    let areas: Vec<(Uuid, i16, i32, i64, i64)> = sqlx::query_as(
        "SELECT m.workspace_id, oml_search_memory_kind(m.kind), count(DISTINCT m.id)::int4, \
                sum(u.search_len)::int8, count(*)::int8 \
           FROM memories m \
          CROSS JOIN LATERAL oml_search_units(m.tenant_id, m.id, m.kind, m.search_vector, \
                                              m.search_len) u \
          WHERE m.tenant_id = $1 \
            AND m.status = 'promoted' AND m.is_tip AND NOT m.retirement \
            AND m.kind IN ('memory', 'derived_fact', 'document') \
          GROUP BY 1, 2",
    )
    .bind(tenant)
    .fetch_all(&mut *tx)
    .await
    .expect("areas");
    tx.commit().await.expect("commit");
    (
        terms
            .into_iter()
            .map(|(w, k, t, n)| ((w, k, t), n))
            .collect(),
        areas
            .into_iter()
            .map(|(w, k, n, l, u)| ((w, k), (n, l, u)))
            .collect(),
    )
}

/// Runs `sql` as the owner under `tenant`'s row security: a row's state set
/// directly, so the postings laws reach every state without the fix acts
/// (ADR-0052 d7).
async fn as_owner(store: &PgStore, tenant: Uuid, sql: &str, id: Uuid) {
    let mut owner = owner_conn(store).await;
    let mut tx = owner.begin().await.expect("begin");
    sqlx::query("SELECT set_config('oml.tenant_id', $1, true)")
        .bind(tenant.to_string())
        .execute(&mut *tx)
        .await
        .expect("tenant");
    sqlx::query(sql)
        .bind(tenant)
        .bind(id)
        .execute(&mut *tx)
        .await
        .expect("owner statement");
    tx.commit().await.expect("commit");
}

/// Promoted, held, superseded, retired, rejected, demoted and steering rows
/// on two workspaces, of both hit kinds; returns (replaced, retired tip,
/// demoted, rejected, served).
async fn lifecycle_rows(rig: &mut ChainRig, store: &PgStore) -> (Uuid, Uuid, Uuid, Uuid, Uuid) {
    let tenant = rig.tenant_id;
    let (wa, wb) = (Uuid::from_u128(0xE2), Uuid::from_u128(0xE3));
    let key = Uuid::from_u128(0xE5);
    let row = |id: u128, node: Uuid, body: &str| {
        held_memory(tenant, node, Uuid::from_u128(id), "rita", key, body)
    };
    for (id, node, body) in [
        (0xB01, wa, "deploy the billing service on friday"),
        (0xB02, wa, "the billing service owns invoices"),
        (0xB03, wb, "never deploy on friday evenings"),
        (0xB04, wb, "invoices are numbered per tenant"),
    ] {
        oml_port_contracts::hold_and_promote(rig, store, row(id, node, body)).await;
    }
    oml_port_contracts::hold_and_promote(
        rig,
        store,
        oml_app::types::MemoryRecord {
            kind: MemoryKind::DerivedFact,
            ..row(0xB05, wa, "billing derived fact for friday")
        },
    )
    .await;
    oml_port_contracts::hold_and_promote(
        rig,
        store,
        oml_app::types::MemoryRecord {
            kind: MemoryKind::Steering,
            ..row(0xB06, wa, "steering says billing")
        },
    )
    .await;
    oml_port_contracts::hold(rig, store, row(0xB07, wa, "billing held notes"))
        .await
        .expect("hold");
    oml_port_contracts::hold(rig, store, row(0xB08, wa, "billing to be rejected"))
        .await
        .expect("hold");
    oml_port_contracts::reject(rig, store, Uuid::from_u128(0xB08))
        .await
        .expect("reject");
    // 0xB01 is replaced by 0xB11; 0xB02 is retired by 0xB12; 0xB04 is
    // demoted by the owner, as the demotion fold will.
    let replaced = row(0xB01, wa, "deploy the billing service on friday");
    oml_port_contracts::supersede(
        rig,
        store,
        &replaced,
        Uuid::from_u128(0xB11),
        "deploy billing on monday",
        false,
    )
    .await;
    let retired = row(0xB02, wa, "the billing service owns invoices");
    oml_port_contracts::supersede(
        rig,
        store,
        &retired,
        Uuid::from_u128(0xB12),
        "the billing service owns invoices",
        true,
    )
    .await;
    as_owner(
        store,
        tenant,
        "UPDATE memories SET status = 'demoted', is_tip = false WHERE tenant_id = $1 AND id = $2",
        Uuid::from_u128(0xB04),
    )
    .await;
    (
        Uuid::from_u128(0xB01),
        Uuid::from_u128(0xB02),
        Uuid::from_u128(0xB04),
        Uuid::from_u128(0xB08),
        Uuid::from_u128(0xB03),
    )
}

/// The counts the trigger keeps equal the served postings counted in scope,
/// per workspace, memory kind and token, through promotion, supersession,
/// retirement, rejection and demotion (ADR-0052 d5, d12).
#[tokio::test]
async fn the_counts_summed_over_readable_nodes_equal_the_postings_counted_in_scope() {
    if !splits().await {
        return;
    }
    let created = Mutex::new(Vec::new());
    let store = fresh_search_store(&created).await;
    let mut rig = ChainRig::new(571);
    rig.seed_chain(&store, 0).await;
    lifecycle_rows(&mut rig, &store).await;
    let (_, terms, areas) = postings_of(&store, rig.tenant_id).await;
    let (want_terms, want_areas) = counts_from_postings(&store, rig.tenant_id).await;
    assert!(!terms.is_empty(), "served versions are counted");
    assert_eq!(terms, want_terms, "per token");
    assert_eq!(areas, want_areas, "per workspace");
    assert_eq!(
        areas.keys().map(|(_, k)| *k).collect::<BTreeSet<_>>(),
        BTreeSet::from([1, 2]),
        "both hit kinds are counted apart"
    );
    drop_dbs(&created).await;
}

/// A superseded, demoted, retired or rejected version keeps its postings,
/// flipped off, and leaves the counts; a held one's are held; the served
/// tip's are served; a steering row and a retirement version have none
/// (ADR-0052 d1, d7, d12).
#[tokio::test]
async fn a_superseded_demoted_or_retired_version_keeps_its_postings_and_leaves_the_counts() {
    if !splits().await {
        return;
    }
    let created = Mutex::new(Vec::new());
    let store = fresh_search_store(&created).await;
    let mut rig = ChainRig::new(572);
    rig.seed_chain(&store, 0).await;
    let (replaced, retired, demoted, rejected, served) = lifecycle_rows(&mut rig, &store).await;
    let (memories, terms, _) = postings_of(&store, rig.tenant_id).await;
    for (what, id) in [
        ("replaced", replaced),
        ("retired", retired),
        ("demoted", demoted),
        ("rejected", rejected),
    ] {
        let (state, n) = memories.get(&id).copied().unwrap_or((-1, 0));
        assert_eq!(state, 2, "the {what} version's postings are off");
        assert!(n > 0, "the {what} version keeps its postings");
    }
    assert_eq!(
        memories[&served].0, 1,
        "the served tip's postings are served"
    );
    assert_eq!(
        memories[&Uuid::from_u128(0xB11)].0,
        1,
        "the successor is served"
    );
    assert_eq!(
        memories[&Uuid::from_u128(0xB07)].0,
        0,
        "a held version's are held"
    );
    assert!(
        !memories.contains_key(&Uuid::from_u128(0xB06)),
        "a steering row has no postings"
    );
    assert!(
        !memories.contains_key(&Uuid::from_u128(0xB12)),
        "a retirement version has no postings"
    );
    // `invoices` was said by the retired and the demoted rows alone among
    // the served: no count holds it.
    let invoices = oml_pg::token_id("invoices");
    assert!(
        !terms.keys().any(|(_, _, t)| *t == invoices),
        "a word no served version says leaves the counts"
    );
    let monday = oml_pg::token_id("monday");
    assert_eq!(
        terms.get(&(Uuid::from_u128(0xE2), 1, monday)),
        Some(&1),
        "the successor's words are counted"
    );
    drop_dbs(&created).await;
}

/// An erased version leaves no posting and no count, whether the erase
/// marks it `erased` or deletes the row; the other versions' stay
/// (ADR-0052 d7; ADR-0005 d4).
#[tokio::test]
async fn an_erased_version_leaves_no_posting_and_no_count() {
    if !splits().await {
        return;
    }
    let created = Mutex::new(Vec::new());
    let store = fresh_search_store(&created).await;
    let mut rig = ChainRig::new(573);
    rig.seed_chain(&store, 0).await;
    let (replaced, _, _, _, served) = lifecycle_rows(&mut rig, &store).await;
    let tenant = rig.tenant_id;
    as_owner(
        &store,
        tenant,
        "UPDATE memories SET status = 'erased', is_tip = false WHERE tenant_id = $1 AND id = $2",
        served,
    )
    .await;
    as_owner(
        &store,
        tenant,
        "UPDATE memories SET status = 'erased' WHERE tenant_id = $1 AND id = $2",
        replaced,
    )
    .await;
    as_owner(
        &store,
        tenant,
        "DELETE FROM review_queue WHERE tenant_id = $1 AND memory_id = $2",
        Uuid::from_u128(0xB07),
    )
    .await;
    as_owner(
        &store,
        tenant,
        "DELETE FROM memories WHERE tenant_id = $1 AND id = $2",
        Uuid::from_u128(0xB07),
    )
    .await;
    let (memories, terms, areas) = postings_of(&store, tenant).await;
    for id in [served, replaced, Uuid::from_u128(0xB07)] {
        assert!(!memories.contains_key(&id), "{id}: no posting is left");
    }
    let evenings = oml_pg::token_id("evenings");
    assert!(
        !terms.keys().any(|(_, _, t)| *t == evenings),
        "the erased version's words leave the counts"
    );
    assert_eq!(
        (terms, areas),
        counts_from_postings(&store, tenant).await,
        "the counts are the remaining served postings'"
    );
    assert!(
        memories.contains_key(&Uuid::from_u128(0xB11)),
        "the other versions keep theirs"
    );
    drop_dbs(&created).await;
}

/// The memories of `tenant` that hold similar keys, with how many, read as
/// the owner under the tenant's row security.
async fn similar_keys_of(store: &PgStore, tenant: Uuid) -> BTreeMap<Uuid, i64> {
    let mut owner = owner_conn(store).await;
    let mut tx = owner.begin().await.expect("begin");
    sqlx::query("SELECT set_config('oml.tenant_id', $1, true)")
        .bind(tenant.to_string())
        .execute(&mut *tx)
        .await
        .expect("tenant");
    let rows: Vec<(Uuid, i64)> = sqlx::query_as(
        "SELECT memory_id, count(*) FROM similar_keys WHERE tenant_id = $1 GROUP BY memory_id",
    )
    .bind(tenant)
    .fetch_all(&mut *tx)
    .await
    .expect("similar keys");
    rows.into_iter().collect()
}

/// A replaced, retired, rejected, demoted or erased version, and a deleted
/// row, holds no similar key, and the keys the check reads never outlive the
/// text they were made from; doctor finds neither a gap nor a drift
/// afterwards (ADR-0050 d17, R4; ADR-0005 d4). A demotion or an erase that
/// leaves `is_tip` set is covered as much as one that clears it.
#[tokio::test]
async fn a_demoted_retired_or_erased_version_leaves_no_similar_key() {
    if !splits().await {
        return;
    }
    let created = Mutex::new(Vec::new());
    let store = fresh_search_store(&created).await;
    let mut rig = ChainRig::new(574);
    rig.seed_chain(&store, 0).await;
    let (replaced, retired, demoted, rejected, served) = lifecycle_rows(&mut rig, &store).await;
    let tenant = rig.tenant_id;
    let before = similar_keys_of(&store, tenant).await;
    for (what, id) in [
        ("replaced", replaced),
        ("retired", retired),
        ("demoted", demoted),
        ("rejected", rejected),
        ("retirement version", Uuid::from_u128(0xB12)),
    ] {
        assert!(!before.contains_key(&id), "the {what} version holds no key");
    }
    for (what, id) in [
        ("served tip", served),
        ("successor", Uuid::from_u128(0xB11)),
        ("held", Uuid::from_u128(0xB07)),
        ("derived fact", Uuid::from_u128(0xB05)),
        ("steering", Uuid::from_u128(0xB06)),
    ] {
        assert!(before.contains_key(&id), "the {what} version holds keys");
    }
    // A demotion and an erase that leave is_tip set.
    as_owner(
        &store,
        tenant,
        "UPDATE memories SET status = 'demoted' WHERE tenant_id = $1 AND id = $2",
        served,
    )
    .await;
    as_owner(
        &store,
        tenant,
        "UPDATE memories SET status = 'erased' WHERE tenant_id = $1 AND id = $2",
        Uuid::from_u128(0xB05),
    )
    .await;
    // A held row erased by deletion.
    as_owner(
        &store,
        tenant,
        "DELETE FROM review_queue WHERE tenant_id = $1 AND memory_id = $2",
        Uuid::from_u128(0xB07),
    )
    .await;
    as_owner(
        &store,
        tenant,
        "DELETE FROM memories WHERE tenant_id = $1 AND id = $2",
        Uuid::from_u128(0xB07),
    )
    .await;
    let after = similar_keys_of(&store, tenant).await;
    for id in [served, Uuid::from_u128(0xB05), Uuid::from_u128(0xB07)] {
        assert!(!after.contains_key(&id), "{id}: no key is left");
    }
    assert_eq!(
        after.keys().copied().collect::<Vec<_>>(),
        vec![Uuid::from_u128(0xB06), Uuid::from_u128(0xB11)],
        "the other versions keep theirs"
    );
    let health = store
        .postings_health(tenant)
        .await
        .expect("health")
        .expect("PostgreSQL keeps keys");
    assert_eq!(
        (health.similar_unfilled, health.similar_drift),
        (0, 0),
        "{health:?}"
    );
    drop_dbs(&created).await;
}

/// A document version's passages are written with it and are its search
/// units: each passage's postings carry its ordinal, the counts take the
/// version once and its units' lengths and agree with the postings, the
/// health check reads clean, and the owner's refill leaves the counts as the
/// fold kept them (ADR-0081 d3, d4; R6 amended; migration 0059). Its
/// erasure is
/// `a_documents_passages_postings_words_and_sparse_entries_go_with_its_erasure`.
#[tokio::test]
async fn a_document_versions_passages_are_its_search_units_and_the_refill_keeps_their_counts() {
    if !splits().await {
        return;
    }
    let created = Mutex::new(Vec::new());
    let store = fresh_search_store(&created).await;
    let mut rig = ChainRig::new(591);
    rig.seed_chain(&store, 0).await;
    let tenant = rig.tenant_id;
    let wa = Uuid::from_u128(0xD5);
    let doc = Uuid::from_u128(0xD51);
    let body = "# Guide\n\nIntro words.\n\n## One\n\nFirst part.\n\n## Two\n\nSecond part.\n";
    oml_port_contracts::hold_and_promote(
        &mut rig,
        &store,
        MemoryRecord {
            kind: MemoryKind::Document,
            claim_key: "doc/guide".to_owned(),
            kind_fields: Some(Box::new(oml_app::types::KindFields::Document {
                title: Some("Guide".to_owned()),
            })),
            format: Box::new(oml_app::types::FormatFields {
                media_type: "text/markdown".to_owned(),
                ..Default::default()
            }),
            ..held_memory(tenant, wa, doc, "rita", Uuid::from_u128(0xE5), body)
        },
    )
    .await;
    let mut owner = owner_conn(&store).await;
    let mut tx = owner.begin().await.expect("begin");
    sqlx::query("SELECT set_config('oml.tenant_id', $1, true)")
        .bind(tenant.to_string())
        .execute(&mut *tx)
        .await
        .expect("tenant");
    let passages: Vec<(i32, i32, i32, String, i32, String)> = sqlx::query_as(
        "SELECT ordinal, start_line, end_line, fragment, body_bytes, search_text \
           FROM document_passages WHERE tenant_id = $1 AND memory_id = $2 ORDER BY ordinal",
    )
    .bind(tenant)
    .bind(doc)
    .fetch_all(&mut *tx)
    .await
    .expect("passages");
    let ordinals: Vec<i32> = sqlx::query_scalar(
        "SELECT DISTINCT ordinal FROM search_postings \
          WHERE tenant_id = $1 AND memory_id = $2 AND kind = 1 ORDER BY 1",
    )
    .bind(tenant)
    .bind(doc)
    .fetch_all(&mut *tx)
    .await
    .expect("ordinals");
    tx.commit().await.expect("commit");
    assert_eq!(
        passages
            .iter()
            .map(|p| (p.0, p.1, p.2, p.3.as_str(), p.4))
            .collect::<Vec<_>>(),
        vec![
            (0, 1, 3, "guide", 21),
            (1, 5, 7, "one", 19),
            (2, 9, 11, "two", 20),
        ],
        "the passages the one rule cuts, with their served bytes"
    );
    assert_eq!(passages[1].5, "Guide > One\n\n## One\n\nFirst part.");
    assert_eq!(ordinals, vec![0, 1, 2], "one unit per passage, none whole");
    let (_, terms, areas) = postings_of(&store, tenant).await;
    assert_eq!(
        (terms, areas),
        counts_from_postings(&store, tenant).await,
        "the counts are the passages'"
    );
    let health = store
        .postings_health(tenant)
        .await
        .expect("health")
        .expect("PostgreSQL keeps postings");
    assert_eq!(
        (
            health.unfilled,
            health.served_behind,
            health.workspace_drift,
            health.term_drift
        ),
        (0, 0, 0, 0),
        "{health:?}"
    );
    as_owner(
        &store,
        tenant,
        "SELECT $2::uuid IS NOT NULL, oml_search_postings_refill($1)",
        doc,
    )
    .await;
    let (_, terms, areas) = postings_of(&store, tenant).await;
    assert_eq!(
        (terms, areas),
        counts_from_postings(&store, tenant).await,
        "the refill keeps the counts the fold kept"
    );
    drop_dbs(&created).await;
}

/// Doctor's similar-key health names a version with no key and a key in the
/// wrong state, from the sample it reads, and reads clean again after the
/// owner's refill (ADR-0050 d15, d17).
#[tokio::test]
async fn the_similar_health_names_a_missing_key_and_a_wrong_state_until_a_refill() {
    if !splits().await {
        return;
    }
    let created = Mutex::new(Vec::new());
    let store = fresh_search_store(&created).await;
    let mut rig = ChainRig::new(575);
    rig.seed_chain(&store, 0).await;
    let (_, _, _, _, served) = lifecycle_rows(&mut rig, &store).await;
    let tenant = rig.tenant_id;
    let health = || async {
        let h = store
            .postings_health(tenant)
            .await
            .expect("health")
            .expect("PostgreSQL keeps keys");
        (h.similar_partition, h.similar_unfilled, h.similar_drift)
    };
    assert_eq!(health().await, (true, 0, 0));
    as_owner(
        &store,
        tenant,
        "DELETE FROM similar_keys WHERE tenant_id = $1 AND memory_id = $2",
        served,
    )
    .await;
    assert_eq!(
        health().await,
        (true, 1, 0),
        "a served version without keys"
    );
    as_owner(
        &store,
        tenant,
        "UPDATE similar_keys SET state = 0 WHERE tenant_id = $1 AND memory_id = $2",
        Uuid::from_u128(0xB11),
    )
    .await;
    assert_eq!(health().await, (true, 1, 1), "keys in another state");
    let mut owner = owner_conn(&store).await;
    let mut tx = owner.begin().await.expect("begin");
    sqlx::query("SELECT set_config('oml.tenant_id', $1, true)")
        .bind(tenant.to_string())
        .execute(&mut *tx)
        .await
        .expect("tenant");
    sqlx::query("SELECT oml_similar_keys_refill($1)")
        .bind(tenant)
        .execute(&mut *tx)
        .await
        .expect("refill");
    tx.commit().await.expect("commit");
    assert_eq!(health().await, (true, 0, 0), "a refill repairs both");
    drop_dbs(&created).await;
}

/// The `bm25_postings` statement reads the postings by their token index as
/// the serving role, under row security: integer equality is leakproof, so
/// the policy leaves the index usable (ADR-0052 Context, d1).
#[tokio::test]
async fn the_bm25_postings_statement_reads_the_postings_by_their_index_under_row_security() {
    if !splits().await {
        return;
    }
    let created = Mutex::new(Vec::new());
    let store = fresh_search_store(&created).await;
    let mut rig = ChainRig::new(574);
    rig.seed_chain(&store, 0).await;
    let wa = Uuid::from_u128(0xE2);
    lexeme_rows(&mut rig, &store, wa).await;
    let token = oml_pg::token_id("deploy");
    // The statement a scope without documents runs, and the one that reads
    // passages too (ADR-0081 d4): each reads the postings by the index.
    for statement in [
        oml_pg::bm25_postings_sql(),
        oml_pg::bm25_postings_units_sql(),
    ] {
        let mut tx = store.pool().begin().await.expect("begin");
        sqlx::query("SELECT set_config('oml.tenant_id', $1, true)")
            .bind(rig.tenant_id.to_string())
            .execute(&mut *tx)
            .await
            .expect("tenant");
        // Sequential scans off, so a plan that can use the index does: on five
        // rows the planner would otherwise scan, and the law is that it may.
        sqlx::query("SET LOCAL enable_seqscan = off")
            .execute(&mut *tx)
            .await
            .expect("seqscan off");
        let plan: Vec<String> = sqlx::query_scalar(&format!("EXPLAIN (COSTS OFF) {statement}"))
            .bind(rig.tenant_id)
            .bind(vec![wa])
            .bind(vec![1_i16, 2])
            .bind(Vec::<Uuid>::new())
            .bind(vec!["deploy".to_owned()])
            .bind(vec![token])
            .bind(vec![2.0_f64])
            .bind(5.0_f64)
            .bind(10.0_f64)
            .bind(vec![token])
            .bind(Some(10_i64))
            .bind(false)
            .bind(1_i64)
            .bind(10_i64)
            .bind(i64::MIN)
            .fetch_all(&mut *tx)
            .await
            .expect("plan");
        tx.commit().await.expect("commit");
        let plan = plan.join("\n");
        assert!(
            plan.lines()
                .any(|l| l.contains("Index Cond") && l.contains("token_id")),
            "the token is an index condition under the policy: {plan}"
        );
        // The served index carries what a score needs, ordered by workspace after
        // the token, so a recall reads its readable workspaces' postings alone,
        // without the heap (ADR-0052 d1, open question 1).
        assert!(
            plan.lines()
                .any(|l| l.contains("Index Only Scan") && l.contains("kind_token_id_workspace_id")),
            "an index-only scan of the partition's search_postings_served: {plan}"
        );
        assert!(
            plan.lines().any(|l| l.contains("Index Cond")
                && l.contains("token_id")
                && l.contains("workspace_id")),
            "the readable workspaces are an index condition beside the token: {plan}"
        );
    }
    // The parent keeps no statistics of its own, which an ANALYZE of it
    // would gather across every tenant; the tenant's partition keeps its own
    // (#134; review F5).
    let mut owner = owner_conn(&store).await;
    let targets: Vec<(String, Option<i16>)> = sqlx::query_as(
        "SELECT c.relname::text, a.attstattarget::int2 FROM pg_attribute a \
           JOIN pg_class c ON c.oid = a.attrelid \
          WHERE a.attname = 'token_id' \
            AND (c.relname = 'search_postings' OR c.relname = $1) ORDER BY 1",
    )
    .bind(format!("search_postings_t_{}", rig.tenant_id.simple()))
    .fetch_all(&mut owner)
    .await
    .expect("statistics targets");
    assert_eq!(targets.len(), 2, "{targets:?}");
    assert_eq!(
        targets[0].1,
        Some(0),
        "the parent gathers none: {targets:?}"
    );
    assert_ne!(
        targets[1].1,
        Some(0),
        "the partition keeps its own: {targets:?}"
    );
    drop_dbs(&created).await;
}

/// A database shaped like v0.5.5's, migrated through 0020 and holding
/// promoted, held, replaced and rejected memories, migrates through 0021:
/// its postings and counts are those the trigger writes for the same rows
/// written after 0021, nothing is journalled, and `bm25_postings` ranks as
/// it does over them (ADR-0052 d8, d12).
#[tokio::test]
async fn a_v0_5_5_database_migrated_through_0021_ranks_as_one_written_after_it() {
    if !splits().await {
        return;
    }
    let created = Mutex::new(Vec::new());
    let (db, mut conn) = schema_through(&created, 20).await;
    let upgraded = PgStore::connect(&serving_url(&db))
        .await
        .expect("connect")
        .with_owner_url(&owner_url(&db));
    // Seeded at the full schema, its approval included, then copied in SQL
    // into the earlier schema, which keeps none (ADR-0091 d6); the twin.s
    // full schema is sent one.
    let (seed_db, seed) = seed_store(&created).await;
    let mut rig = ChainRig::new(575);
    rig.seed_chain(&seed, 0).await;
    let wa = Uuid::from_u128(0xE2);
    lexeme_rows(&mut rig, &seed, wa).await;
    lifecycle_rows(&mut rig, &seed).await;
    seed_before_rename(&seed_db, &db, &upgraded).await;
    let journal_before: i64 = sqlx::query_scalar("SELECT count(*) FROM journal")
        .fetch_one(&mut conn)
        .await
        .expect("count");
    upgraded
        .migrate(&owner_url(&db))
        .await
        .expect("0021 applies over a v0.5.5 database");
    let upgraded = upgraded.with_search_probe().await.expect("probe");
    let journal_after: i64 = sqlx::query_scalar("SELECT count(*) FROM journal")
        .fetch_one(&mut conn)
        .await
        .expect("count");
    assert_eq!(
        journal_after, journal_before,
        "the upgrade journals nothing"
    );
    let applied: i64 =
        sqlx::query_scalar("SELECT max(version) FROM _sqlx_migrations WHERE success")
            .fetch_one(&mut conn)
            .await
            .expect("versions");
    // The ledger's highest version is read (ADR-0030 d14).
    assert_eq!(applied, 100, "every migration through 0100_proposer_person");
    drop(conn);

    let fresh = fresh_search_store(&created).await;
    let mut twin = ChainRig::new(575);
    twin.seed_chain(&fresh, 0).await;
    lexeme_rows(&mut twin, &fresh, wa).await;
    lifecycle_rows(&mut twin, &fresh).await;
    let filled = postings_of(&upgraded, rig.tenant_id).await;
    assert!(
        !filled.0.is_empty(),
        "0021 fills the postings of existing rows"
    );
    assert_eq!(
        filled,
        postings_of(&fresh, twin.tenant_id).await,
        "the filled postings and counts are the ones the writes keep"
    );
    let list = |store: &PgStore, tenant: Uuid, query: &'static str| {
        let store = store.clone();
        async move {
            store
                .retrieve(
                    tenant,
                    RetrieverKind::Bm25Postings,
                    &CandidateScope {
                        reference: None,
                        anchor: oml_app::types::AnchorFilter::default(),
                        promoted_nodes: vec![wa, Uuid::from_u128(0xE3)],
                        kinds: oml_app::types::HIT_KINDS.to_vec(),
                        instructions: Vec::new(),
                        counted_kinds: oml_app::types::HIT_KINDS.to_vec(),
                        own_held: Some(OwnHeldScope {
                            any_author_nodes: Vec::new(),
                            author_key_ids: vec![Uuid::from_u128(0xE5)],
                            nodes: vec![wa],
                            current_scanner: None,
                        }),
                        expired_at: None,
                        as_of: None,
                    },
                    RetrievalQuery {
                        query,
                        match_mode: MatchMode::Any,
                        k: 50,
                        sparse: &[],
                        window: None,
                        within: &[],
                    },
                )
                .await
                .expect("bm25_postings")
        }
    };
    for query in [
        "price",
        "the prices of aluminium",
        "invoice filters",
        "deploy canary",
        "billing friday",
        "AM-7741",
        "zebra",
    ] {
        assert_eq!(
            list(&upgraded, rig.tenant_id, query).await,
            list(&fresh, twin.tenant_id, query).await,
            "{query}: the upgraded database ranks as a fresh one"
        );
    }
    drop_dbs(&created).await;
}

/// The postings' health doctor reads (ADR-0052 d12): clean where the
/// trigger kept everything; then each fault named by its own count — a
/// served version whose postings are gone (behind, and the fill
/// incomplete), a version of another state whose postings are gone (the
/// fill incomplete alone), a workspace's count drifting from its versions,
/// a token's count drifting from its postings; and clean again after the
/// owner's refill.
#[tokio::test]
async fn the_postings_health_is_clean_where_the_trigger_kept_it_and_names_each_fault_until_a_refill()
 {
    if !splits().await {
        return;
    }
    let created = Mutex::new(Vec::new());
    let store = fresh_search_store(&created).await;
    let mut rig = ChainRig::new(576);
    rig.seed_chain(&store, 0).await;
    let (_, _, _, _, served) = lifecycle_rows(&mut rig, &store).await;
    let tenant = rig.tenant_id;
    let health = |store: &PgStore| {
        let store = store.clone();
        async move {
            store
                .postings_health(tenant)
                .await
                .expect("health")
                .expect("PostgreSQL keeps postings")
        }
    };
    let clean = health(&store).await;
    assert!(clean.partition, "the tenant's postings partition exists");
    assert_eq!(
        (
            clean.unfilled,
            clean.served_behind,
            clean.workspace_drift,
            clean.term_drift
        ),
        (0, 0, 0, 0),
        "{clean:?}"
    );
    assert!(clean.terms_checked > 0, "{clean:?}");

    as_owner(
        &store,
        tenant,
        "DELETE FROM search_postings WHERE tenant_id = $1 AND memory_id = $2",
        served,
    )
    .await;
    as_owner(
        &store,
        tenant,
        "DELETE FROM search_postings WHERE tenant_id = $1 AND memory_id = $2",
        Uuid::from_u128(0xB07),
    )
    .await;
    as_owner(
        &store,
        tenant,
        "UPDATE search_workspace_rows SET rows = rows + 1 \
          WHERE tenant_id = $1 AND workspace_id = $2",
        Uuid::from_u128(0xE2),
    )
    .await;
    as_owner(
        &store,
        tenant,
        "UPDATE search_term_rows SET rows = rows + 1 \
          WHERE tenant_id = $1 AND workspace_id = $2",
        Uuid::from_u128(0xE2),
    )
    .await;
    let faulty = health(&store).await;
    assert_eq!(faulty.served_behind, 1, "the served version: {faulty:?}");
    assert_eq!(
        faulty.unfilled, 2,
        "the served and the held version: {faulty:?}"
    );
    assert_eq!(
        faulty.workspace_drift, 2,
        "0xE2's two count rows, memory and derived_fact: {faulty:?}"
    );
    assert!(faulty.term_drift > 0, "{faulty:?}");

    as_owner(
        &store,
        tenant,
        "SELECT oml_search_postings_refill($1) WHERE $2::uuid IS NOT NULL",
        Uuid::nil(),
    )
    .await;
    let refilled = health(&store).await;
    assert_eq!(refilled, clean, "the refill restores what the trigger kept");
    assert_eq!(
        postings_of(&store, tenant).await.1,
        counts_from_postings(&store, tenant).await.0,
        "the refilled counts are the served postings'"
    );
    drop_dbs(&created).await;
}

/// The served state alone of the postings, the counts and the refill are
/// the trigger's and the owner's: the serving role may not run the refill
/// (ADR-0052 d12; review F3).
#[tokio::test]
async fn the_serving_role_may_not_run_the_postings_refill() {
    if !splits().await {
        return;
    }
    let created = Mutex::new(Vec::new());
    let store = fresh_search_store(&created).await;
    let mut rig = ChainRig::new(577);
    rig.seed_chain(&store, 0).await;
    let mut tx = store.pool().begin().await.expect("begin");
    sqlx::query("SELECT set_config('oml.tenant_id', $1, true)")
        .bind(rig.tenant_id.to_string())
        .execute(&mut *tx)
        .await
        .expect("tenant");
    let refused = sqlx::query("SELECT oml_search_postings_refill($1)")
        .bind(rig.tenant_id)
        .execute(&mut *tx)
        .await
        .expect_err("the serving role is refused");
    assert_eq!(
        refused
            .as_database_error()
            .and_then(|e| e.code())
            .as_deref(),
        Some("42501"),
        "{refused}"
    );
    drop(tx);
    drop_dbs(&created).await;
}

/// A refill holds its own tenant's writes, by that tenant's chain lock,
/// and no other tenant's: another tenant's write commits while it runs
/// (ADR-0052 d12; review F3).
#[tokio::test]
async fn a_refill_holds_its_own_tenants_writes_and_no_other_tenants() {
    if !splits().await {
        return;
    }
    let created = Mutex::new(Vec::new());
    let store = fresh_search_store(&created).await;
    let mut mine = ChainRig::new(578);
    mine.seed_chain(&store, 0).await;
    lifecycle_rows(&mut mine, &store).await;
    let mut theirs = ChainRig::new(579);
    theirs.seed_chain(&store, 0).await;
    let mut owner = owner_conn(&store).await;
    let mut refill = owner.begin().await.expect("begin");
    sqlx::query("SELECT set_config('oml.tenant_id', $1, true)")
        .bind(mine.tenant_id.to_string())
        .execute(&mut *refill)
        .await
        .expect("tenant");
    sqlx::query("SELECT oml_search_postings_refill($1)")
        .bind(mine.tenant_id)
        .execute(&mut *refill)
        .await
        .expect("refill");
    let other = held_memory(
        theirs.tenant_id,
        Uuid::from_u128(0xE2),
        Uuid::from_u128(0xC01),
        "rita",
        Uuid::from_u128(0xE5),
        "another tenant writes during the refill",
    );
    let written = tokio::time::timeout(
        std::time::Duration::from_secs(5),
        oml_port_contracts::hold(&mut theirs, &store, other),
    )
    .await;
    assert!(
        matches!(written, Ok(Ok(_))),
        "another tenant's write is not held by the refill: {written:?}"
    );
    let own = held_memory(
        mine.tenant_id,
        Uuid::from_u128(0xE2),
        Uuid::from_u128(0xC02),
        "rita",
        Uuid::from_u128(0xE5),
        "this tenant waits for its refill",
    );
    let waited = tokio::time::timeout(
        std::time::Duration::from_millis(1_500),
        oml_port_contracts::hold(&mut mine, &store, own),
    )
    .await;
    assert!(
        waited.is_err(),
        "the refilled tenant's write waits: {waited:?}"
    );
    refill.commit().await.expect("commit");
    drop(owner);
    drop_dbs(&created).await;
}

/// A tenant whose postings partition is missing, as a lead before 0021
/// leaves a tenant it creates after another lead migrated, has every memory
/// write refused; the next start's migration creates the partition and
/// fills it, and its writes resume (ADR-0052 d1; review F4).
#[tokio::test]
async fn a_tenant_without_a_postings_partition_gets_one_at_the_next_start_and_its_writes_resume() {
    if !splits().await {
        return;
    }
    let created = Mutex::new(Vec::new());
    let store = fresh_search_store(&created).await;
    let mut rig = ChainRig::new(580);
    rig.seed_chain(&store, 0).await;
    lifecycle_rows(&mut rig, &store).await;
    let tenant = rig.tenant_id;
    let partition = format!("search_postings_t_{}", tenant.simple());
    let mut owner = owner_conn(&store).await;
    owner
        .execute(format!("ALTER TABLE search_postings DETACH PARTITION {partition}").as_str())
        .await
        .expect("detach");
    owner
        .execute(format!("DROP TABLE {partition}").as_str())
        .await
        .expect("drop");
    drop(owner);
    let row = |id: u128| {
        held_memory(
            tenant,
            Uuid::from_u128(0xE2),
            Uuid::from_u128(id),
            "rita",
            Uuid::from_u128(0xE5),
            "written while the partition is missing",
        )
    };
    assert!(
        oml_port_contracts::hold(&mut rig, &store, row(0xC10))
            .await
            .is_err(),
        "a write needs the tenant's postings partition"
    );
    let health = store
        .postings_health(tenant)
        .await
        .expect("health")
        .expect("pg");
    assert!(!health.partition, "{health:?}");
    let db: String = sqlx::query_scalar("SELECT current_database()::text")
        .fetch_one(store.pool())
        .await
        .expect("db");
    store
        .migrate(&owner_url(&db))
        .await
        .expect("the next start migrates");
    let health = store
        .postings_health(tenant)
        .await
        .expect("health")
        .expect("pg");
    assert!(health.partition, "the start creates it: {health:?}");
    assert_eq!(
        (
            health.unfilled,
            health.served_behind,
            health.workspace_drift,
            health.term_drift
        ),
        (0, 0, 0, 0),
        "and fills it: {health:?}"
    );
    oml_port_contracts::hold(&mut rig, &store, row(0xC11))
        .await
        .expect("writes resume");
    drop_dbs(&created).await;
}

/// The health check's word-count sample moves: drift in a count past the
/// first 200 a fixed sample would read is found within a few reads
/// (ADR-0052 d12; review F7).
#[tokio::test]
async fn the_postings_health_samples_word_counts_across_the_whole_range() {
    if !splits().await {
        return;
    }
    let created = Mutex::new(Vec::new());
    let store = fresh_search_store(&created).await;
    let mut rig = ChainRig::new(581);
    rig.seed_chain(&store, 0).await;
    let tenant = rig.tenant_id;
    let words: Vec<String> = (0..600).map(|i| format!("word{i:04}")).collect();
    for (n, chunk) in words.chunks(100).enumerate() {
        let m = held_memory(
            tenant,
            Uuid::from_u128(0xE2),
            Uuid::from_u128(0xD00 + n as u128),
            "rita",
            Uuid::from_u128(0xE5),
            &chunk.join(" "),
        );
        oml_port_contracts::hold_and_promote(&mut rig, &store, m).await;
    }
    // The count of the largest token: past any fixed first 200.
    as_owner(
        &store,
        tenant,
        "UPDATE search_term_rows SET rows = rows + 1 WHERE tenant_id = $1 AND token_id = \
          (SELECT max(token_id) FROM search_term_rows WHERE tenant_id = $1) AND $2::uuid IS NOT NULL",
        Uuid::nil(),
    )
    .await;
    let mut found = false;
    for _ in 0..20 {
        let h = store
            .postings_health(tenant)
            .await
            .expect("health")
            .expect("pg");
        found |= h.term_drift > 0;
    }
    assert!(found, "twenty reads sample the drifted count at least once");
    drop_dbs(&created).await;
}

/// The counts' writes lock rows in token order alone, so concurrent writes
/// that skip the chain lock, as a future encoder or repair may, neither
/// deadlock nor race a count below zero (ADR-0052 d5; review F9).
#[tokio::test]
async fn concurrent_count_updates_without_the_chain_lock_never_deadlock() {
    if !splits().await {
        return;
    }
    let created = Mutex::new(Vec::new());
    let store = fresh_search_store(&created).await;
    let mut rig = ChainRig::new(582);
    rig.seed_chain(&store, 0).await;
    let tenant = rig.tenant_id;
    let db: String = sqlx::query_scalar("SELECT current_database()::text")
        .fetch_one(store.pool())
        .await
        .expect("db");
    // Half the words already counted once, so a take-back deletes some rows
    // and updates others in the same call.
    let half = "alpha bravo charlie delta echo foxtrot golf hotel india juliet";
    let all = format!("{half} kilo lima mike november oscar papa quebec romeo sierra tango");
    let seed =
        format!("SELECT oml_search_count($1, $2, 1::int2, to_tsvector('simple', '{half}'), 10, 1)");
    let mut tasks = Vec::new();
    {
        let mut c = PgConnection::connect(&owner_url(&db)).await.expect("owner");
        let mut tx = c.begin().await.expect("begin");
        sqlx::query("SELECT set_config('oml.tenant_id', $1, true)")
            .bind(tenant.to_string())
            .execute(&mut *tx)
            .await
            .expect("tenant");
        sqlx::query(&seed)
            .bind(tenant)
            .bind(Uuid::from_u128(0xE2))
            .execute(&mut *tx)
            .await
            .expect("seed");
        tx.commit().await.expect("commit");
    }
    for worker in 0..6 {
        let url = owner_url(&db);
        let all = all.clone();
        tasks.push(tokio::spawn(async move {
            let mut c = PgConnection::connect(&url).await.expect("owner");
            for i in 0..60 {
                let delta = if (i + worker) % 2 == 0 { 1 } else { -1 };
                let mut tx = c.begin().await.expect("begin");
                sqlx::query("SELECT set_config('oml.tenant_id', $1, true)")
                    .bind(tenant.to_string())
                    .execute(&mut *tx)
                    .await
                    .expect("tenant");
                let sql = format!(
                    "SELECT oml_search_count($1, $2, 1::int2, to_tsvector('simple', '{all}'), 20, {delta})"
                );
                if let Err(e) = sqlx::query(&sql)
                    .bind(tenant)
                    .bind(Uuid::from_u128(0xE2))
                    .execute(&mut *tx)
                    .await
                {
                    return Err(e.to_string());
                }
                tx.commit().await.expect("commit");
            }
            Ok(())
        }));
    }
    for t in tasks {
        let done = t.await.expect("task");
        assert!(
            done.is_ok(),
            "no deadlock and no count below zero: {done:?}"
        );
    }
    drop_dbs(&created).await;
}

/// Rows of `search_sparse_queue` for `tenant`, and kind 2 postings per
/// version, as the owner sees them (ADR-0052 d15).
async fn sparse_state_of(store: &PgStore, tenant: Uuid) -> (i64, BTreeMap<Uuid, i64>) {
    let mut owner = owner_conn(store).await;
    let mut tx = owner.begin().await.expect("begin");
    sqlx::query("SELECT set_config('oml.tenant_id', $1, true)")
        .bind(tenant.to_string())
        .execute(&mut *tx)
        .await
        .expect("tenant");
    let queued: i64 =
        sqlx::query_scalar("SELECT count(*) FROM search_sparse_queue WHERE tenant_id = $1")
            .bind(tenant)
            .fetch_one(&mut *tx)
            .await
            .expect("queue");
    let kind2: Vec<(Uuid, i64)> = sqlx::query_as(
        "SELECT memory_id, count(*) FROM search_postings WHERE tenant_id = $1 AND kind = 2 \
          GROUP BY memory_id",
    )
    .bind(tenant)
    .fetch_all(&mut *tx)
    .await
    .expect("kind 2");
    tx.commit().await.expect("commit");
    (queued, kind2.into_iter().collect())
}

/// With no sparse pipeline ever served, nothing is queued for the encoder:
/// not by a write, a promotion, a supersession, nor by the owner's refill,
/// so a deployment on the default pipelines keeps no queue (ADR-0052 d15,
/// amended on review).
#[tokio::test]
async fn with_sparse_never_served_writes_and_refills_enqueue_nothing() {
    if !splits().await {
        return;
    }
    let created = Mutex::new(Vec::new());
    let store = fresh_search_store(&created).await;
    let mut rig = ChainRig::new(581);
    rig.seed_chain(&store, 0).await;
    let tenant = rig.tenant_id;
    lifecycle_rows(&mut rig, &store).await;
    assert_eq!(
        sparse_state_of(&store, tenant).await.0,
        0,
        "writes enqueue nothing"
    );
    as_owner(
        &store,
        tenant,
        "SELECT oml_search_postings_refill($1) WHERE $2::uuid IS NOT NULL",
        Uuid::nil(),
    )
    .await;
    assert_eq!(
        sparse_state_of(&store, tenant).await.0,
        0,
        "the refill enqueues nothing"
    );
    drop_dbs(&created).await;
}

/// The owner's refill rebuilds kind 1 and keeps the encoder's kind 2
/// postings, with their versions' states (ADR-0052 d15, d16).
#[tokio::test]
async fn a_refill_keeps_the_encoders_postings() {
    if !splits().await {
        return;
    }
    let created = Mutex::new(Vec::new());
    let store = fresh_search_store(&created).await;
    let mut rig = ChainRig::new(582);
    rig.seed_chain(&store, 0).await;
    let tenant = rig.tenant_id;
    lifecycle_rows(&mut rig, &store).await;
    oml_port_contracts::encode_sparse_backlog(&store).await;
    let (_, before) = sparse_state_of(&store, tenant).await;
    assert!(!before.is_empty(), "the encoder wrote kind 2");
    let states_before = postings_of(&store, tenant).await.0;
    as_owner(
        &store,
        tenant,
        "SELECT oml_search_postings_refill($1) WHERE $2::uuid IS NOT NULL",
        Uuid::nil(),
    )
    .await;
    let (queued, after) = sparse_state_of(&store, tenant).await;
    assert_eq!(after, before, "every version keeps its kind 2 postings");
    assert_eq!(queued, 0, "nothing encoded is queued again");
    assert_eq!(
        postings_of(&store, tenant).await.0,
        states_before,
        "one state per version"
    );
    drop_dbs(&created).await;
}

/// Enqueues `id` for the encoder as the owner, as the trigger does where a
/// sparse pipeline is served.
async fn enqueue_as_owner(store: &PgStore, tenant: Uuid, id: Uuid) {
    as_owner(
        store,
        tenant,
        "INSERT INTO search_sparse_queue (tenant_id, memory_id) VALUES ($1, $2) \
         ON CONFLICT DO NOTHING",
        id,
    )
    .await;
}

/// A queued version that is erased or deleted leaves the queue with its
/// postings, so the encoder never writes for it (ADR-0052 d7, d15).
#[tokio::test]
async fn a_removed_queued_version_leaves_the_queue() {
    if !splits().await {
        return;
    }
    let created = Mutex::new(Vec::new());
    let store = fresh_search_store(&created).await;
    let mut rig = ChainRig::new(583);
    rig.seed_chain(&store, 0).await;
    let tenant = rig.tenant_id;
    let (replaced, _, _, _, served) = lifecycle_rows(&mut rig, &store).await;
    for id in [served, replaced, Uuid::from_u128(0xB07)] {
        enqueue_as_owner(&store, tenant, id).await;
    }
    assert_eq!(sparse_state_of(&store, tenant).await.0, 3);
    as_owner(
        &store,
        tenant,
        "UPDATE memories SET status = 'erased', is_tip = false WHERE tenant_id = $1 AND id = $2",
        served,
    )
    .await;
    as_owner(
        &store,
        tenant,
        "UPDATE memories SET status = 'erased' WHERE tenant_id = $1 AND id = $2",
        replaced,
    )
    .await;
    as_owner(
        &store,
        tenant,
        "DELETE FROM review_queue WHERE tenant_id = $1 AND memory_id = $2",
        Uuid::from_u128(0xB07),
    )
    .await;
    as_owner(
        &store,
        tenant,
        "DELETE FROM memories WHERE tenant_id = $1 AND id = $2",
        Uuid::from_u128(0xB07),
    )
    .await;
    assert_eq!(
        sparse_state_of(&store, tenant).await.0,
        0,
        "erased and deleted versions leave the queue"
    );
    drop_dbs(&created).await;
}

/// The drain's write and a version's removal never deadlock: the drain
/// takes its locks in the trigger's order, the version first, then the
/// queue entry. Interleaved step by step: the drain's first step, then an
/// erase-shaped update whose trigger takes the queue entry, then the
/// drain's second step; both commit (ADR-0052 d15, reviewed).
#[tokio::test]
async fn the_drains_write_and_an_erase_never_deadlock() {
    if !splits().await {
        return;
    }
    let created = Mutex::new(Vec::new());
    let store = fresh_search_store(&created).await;
    let mut rig = ChainRig::new(584);
    rig.seed_chain(&store, 0).await;
    let tenant = rig.tenant_id;
    let (_, _, _, _, served) = lifecycle_rows(&mut rig, &store).await;
    enqueue_as_owner(&store, tenant, served).await;
    let mut drain = store.pool().begin().await.expect("drain");
    sqlx::query("SELECT set_config('oml.tenant_id', $1, true)")
        .bind(tenant.to_string())
        .execute(&mut *drain)
        .await
        .expect("tenant");
    let enqueued: i64 = sqlx::query_scalar(
        "SELECT (extract(epoch FROM enqueued_at) * 1000000)::int8 FROM search_sparse_queue \
          WHERE tenant_id = $1 AND memory_id = $2",
    )
    .bind(tenant)
    .bind(served)
    .fetch_one(&mut *drain)
    .await
    .expect("entry");
    let step = |s: oml_pg::SparseWriteStep| match s {
        oml_pg::SparseWriteStep::TakeEntry => oml_pg::SPARSE_TAKE_ENTRY,
        oml_pg::SparseWriteStep::HoldVersion => oml_pg::SPARSE_HOLD_VERSION,
    };
    let [first, second] = oml_pg::SPARSE_WRITE_ORDER;
    let first_sql = step(first);
    let q = sqlx::query(first_sql).bind(tenant).bind(served);
    let q = if first == oml_pg::SparseWriteStep::TakeEntry {
        q.bind(enqueued)
    } else {
        q
    };
    q.execute(&mut *drain)
        .await
        .expect("the drain's first step");
    let db: String = sqlx::query_scalar("SELECT current_database()::text")
        .fetch_one(store.pool())
        .await
        .expect("db");
    let erase = tokio::spawn(async move {
        let mut owner = PgConnection::connect(&owner_url(&db)).await.expect("owner");
        let mut tx = owner.begin().await.expect("begin");
        sqlx::query("SELECT set_config('oml.tenant_id', $1, true)")
            .bind(tenant.to_string())
            .execute(&mut *tx)
            .await
            .expect("tenant");
        sqlx::query(
            "UPDATE memories SET status = 'erased', is_tip = false \
              WHERE tenant_id = $1 AND id = $2",
        )
        .bind(tenant)
        .bind(served)
        .execute(&mut *tx)
        .await?;
        tx.commit().await
    });
    tokio::time::sleep(std::time::Duration::from_millis(400)).await;
    let q = sqlx::query(step(second)).bind(tenant).bind(served);
    let q = if second == oml_pg::SparseWriteStep::TakeEntry {
        q.bind(enqueued)
    } else {
        q
    };
    let drained = q.execute(&mut *drain).await;
    let drained = match drained {
        Ok(_) => drain.commit().await.map(|_| ()),
        Err(e) => Err(e),
    };
    let erased = erase.await.expect("join");
    assert!(drained.is_ok(), "the drain's write: {drained:?}");
    assert!(erased.is_ok(), "the erase: {erased:?}");
    assert_eq!(sparse_state_of(&store, tenant).await.0, 0);
    drop_dbs(&created).await;
}

/// Turned off, as a lead serving no sparse pipeline turns it at start, the
/// queue empties and stays empty through writes and refills; turned on
/// again by the encoder's pass, a bounded backfill resumes step by step
/// until every version written meanwhile is queued, and the pass encodes
/// them (ADR-0052 d15, HIGH-1 on review).
#[tokio::test]
async fn a_queue_turned_off_stays_empty_and_one_turned_on_backfills_in_resumable_steps() {
    if !splits().await {
        return;
    }
    let created = Mutex::new(Vec::new());
    let store = fresh_search_store(&created).await;
    let mut rig = ChainRig::new(585);
    rig.seed_chain(&store, 0).await;
    let tenant = rig.tenant_id;
    let wa = Uuid::from_u128(0xE2);
    let key = Uuid::from_u128(0xE5);
    oml_port_contracts::encode_sparse_backlog(&store).await;
    oml_port_contracts::hold(
        &mut rig,
        &store,
        oml_port_contracts::held_memory(tenant, wa, Uuid::from_u128(0xC01), "rita", key, "kowari"),
    )
    .await
    .expect("hold");
    assert_eq!(
        sparse_state_of(&store, tenant).await.0,
        1,
        "queued while on"
    );
    assert_eq!(store.sparse_off().await.expect("off"), 1);
    assert_eq!(
        sparse_state_of(&store, tenant).await.0,
        0,
        "off empties the queue"
    );
    for i in 0..5_u128 {
        oml_port_contracts::hold(
            &mut rig,
            &store,
            oml_port_contracts::held_memory(
                tenant,
                wa,
                Uuid::from_u128(0xC10 + i),
                "rita",
                key,
                "kowari burrow",
            ),
        )
        .await
        .expect("hold");
    }
    as_owner(
        &store,
        tenant,
        "SELECT oml_search_postings_refill($1) WHERE $2::uuid IS NOT NULL",
        Uuid::nil(),
    )
    .await;
    assert_eq!(
        sparse_state_of(&store, tenant).await.0,
        0,
        "nothing queued while off"
    );
    let health = store
        .postings_health(tenant)
        .await
        .expect("health")
        .expect("postings");
    assert!(!health.sparse_enabled, "{health:?}");
    // On again: two versions a step, resumed where the last stopped.
    let mut steps = 0;
    let mut queued = 0;
    loop {
        let (n, done) = store.sparse_backfill(tenant, 2).await.expect("step");
        queued += n;
        steps += 1;
        if done {
            break;
        }
        assert!(steps < 20, "the backfill ends");
    }
    assert!(steps >= 3, "bounded: {steps} steps");
    assert_eq!(queued, 6, "every version without kind 2 is queued once");
    assert_eq!(oml_port_contracts::encode_sparse_backlog(&store).await, 6);
    assert_eq!(sparse_state_of(&store, tenant).await.1.len(), 6);
    drop_dbs(&created).await;
}

/// Turning a tenant's sparse state on waits for every write in flight: a
/// write whose trigger read the state off and commits after the backfill's
/// first read would be queued by neither, and the sparse lists would never
/// hold it (ADR-0052 d15). The step holds until that write commits, so its
/// read sees it.
#[tokio::test]
async fn turning_the_sparse_state_on_waits_for_writes_in_flight_so_the_backfill_sees_them() {
    if !splits().await {
        return;
    }
    let created = Mutex::new(Vec::new());
    let store = fresh_search_store(&created).await;
    let mut rig = ChainRig::new(587);
    rig.seed_chain(&store, 0).await;
    let tenant = rig.tenant_id;
    // A write in flight: its transaction holds the lock every insert or
    // update of a memory takes, and has not committed.
    let mut writer = owner_conn(&store).await;
    let mut tx = writer.begin().await.expect("begin");
    sqlx::query("LOCK TABLE memories IN ROW EXCLUSIVE MODE")
        .execute(&mut *tx)
        .await
        .expect("a write's lock");
    let step = store.sparse_backfill(tenant, 10);
    tokio::pin!(step);
    assert!(
        tokio::time::timeout(std::time::Duration::from_millis(500), &mut step)
            .await
            .is_err(),
        "the first step waits for the write in flight"
    );
    tx.commit().await.expect("the write commits");
    let (_, done) = tokio::time::timeout(std::time::Duration::from_secs(10), step)
        .await
        .expect("the step proceeds once the write committed")
        .expect("step");
    assert!(done, "one step reads every version");
    // On already: a later step takes no lock, so writes never wait for it.
    let mut writer = owner_conn(&store).await;
    let mut tx = writer.begin().await.expect("begin");
    sqlx::query("LOCK TABLE memories IN ROW EXCLUSIVE MODE")
        .execute(&mut *tx)
        .await
        .expect("a write's lock");
    tokio::time::timeout(
        std::time::Duration::from_secs(5),
        store.sparse_backfill(tenant, 10),
    )
    .await
    .expect("a step on a state already on does not wait")
    .expect("step");
    tx.commit().await.expect("commit");
    drop_dbs(&created).await;
}

/// A version enqueued again after the drain read it is not written with
/// the claim read before: the guarded take finds a newer entry, writes
/// nothing, and the next read carries the new claim (ADR-0052 d15; L3 on
/// review).
#[tokio::test]
async fn a_version_enqueued_again_after_its_read_is_not_written_with_the_older_claim() {
    if !splits().await {
        return;
    }
    let created = Mutex::new(Vec::new());
    let store = fresh_search_store(&created).await;
    let mut rig = ChainRig::new(586);
    rig.seed_chain(&store, 0).await;
    let tenant = rig.tenant_id;
    oml_port_contracts::encode_sparse_backlog(&store).await;
    let id = Uuid::from_u128(0xC21);
    oml_port_contracts::hold(
        &mut rig,
        &store,
        oml_port_contracts::held_memory(
            tenant,
            Uuid::from_u128(0xE2),
            id,
            "rita",
            Uuid::from_u128(0xE5),
            "mulgara notes",
        ),
    )
    .await
    .expect("hold");
    let read = store.sparse_pending(tenant, 10).await.expect("pending");
    assert_eq!(read.len(), 1);
    as_owner(
        &store,
        tenant,
        "UPDATE memories SET claim = claim || ' revised' WHERE tenant_id = $1 AND id = $2",
        id,
    )
    .await;
    assert!(
        !store
            .sparse_write(
                tenant,
                &read[0],
                &[oml_app::doubles::FakeSparseEncoder::document(
                    &read[0].units[0].text
                )]
            )
            .await
            .expect("write"),
        "the older read writes nothing"
    );
    assert!(sparse_state_of(&store, tenant).await.1.is_empty());
    assert_eq!(oml_port_contracts::encode_sparse_backlog(&store).await, 1);
    let list = store.sparse_pending(tenant, 10).await.expect("pending");
    assert!(list.is_empty(), "written with the new claim and dequeued");
    drop_dbs(&created).await;
}

/// Migration 0026 is shaped to run on a live database, as 0025 is: it waits
/// for a lock 5 s at most, adds its check NOT VALID and validates it apart,
/// and builds each partition's index on its own and attaches it to an
/// index created ON ONLY the parent; over a database with a tenant
/// partition the check ends validated and every index valid and attached
/// (proposed ADR-0059 d11).
#[tokio::test]
async fn migration_0026_is_live_safe_and_leaves_every_partitions_indexes_attached() {
    let sql = MIGRATOR
        .iter()
        .find(|m| m.version == 26)
        .expect("migration 0026")
        .sql
        .to_string();
    for shape in [
        "SET LOCAL lock_timeout = '5s'",
        ") NOT VALID;",
        "VALIDATE CONSTRAINT memories_valid_time_ends",
        "ON ONLY memories (tenant_id, valid_from_us)",
        "ON ONLY memories (tenant_id, valid_until_us)",
        "ATTACH PARTITION",
    ] {
        assert!(sql.contains(shape), "0026 lacks {shape:?}");
    }
    if !splits().await {
        return;
    }
    let created = Mutex::new(Vec::new());
    let (db, mut conn) = schema_through(&created, 25).await;
    let store = PgStore::connect(&serving_url(&db))
        .await
        .expect("connect")
        .with_owner_url(&owner_url(&db));
    let mut rig = ChainRig::new(591);
    rig.seed_chain(&store, 0).await;
    store
        .migrate(&owner_url(&db))
        .await
        .expect("0026 applies over a database with a tenant partition");
    let partitions: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM pg_inherits WHERE inhparent = 'memories'::regclass",
    )
    .fetch_one(&mut conn)
    .await
    .expect("partitions");
    assert!(partitions >= 1, "the seeded tenant has a partition");
    for index in ["memories_valid_from", "memories_valid_until"] {
        let (attached, valid): (i64, bool) = sqlx::query_as(
            "SELECT (SELECT count(*) FROM pg_inherits WHERE inhparent = $1::regclass), \
                    (SELECT indisvalid FROM pg_index WHERE indexrelid = $1::regclass)",
        )
        .bind(index)
        .fetch_one(&mut conn)
        .await
        .expect("index");
        assert_eq!(attached, partitions, "{index}: one attached per partition");
        assert!(valid, "{index} is valid once every partition's is attached");
    }
    let validated: bool = sqlx::query_scalar(
        "SELECT convalidated FROM pg_constraint WHERE conname = 'memories_valid_time_ends' \
           AND conrelid = 'memories'::regclass",
    )
    .fetch_one(&mut conn)
    .await
    .expect("constraint");
    assert!(validated, "the check is validated");
    drop(conn);
    drop_dbs(&created).await;
}

/// The expiry cut of `bm25-postings` compares `valid_until_us` with a bound
/// `int8`, leakproof, so under row security the serving role reads the
/// ended versions by `memories_valid_until`'s index condition instead of
/// filtering every dated row of the tenant (proposed ADR-0059 d3).
#[tokio::test]
async fn the_expiry_cut_is_an_index_condition_for_the_serving_role_under_row_security() {
    if !splits().await {
        return;
    }
    let created = Mutex::new(Vec::new());
    let store = fresh_search_store(&created).await;
    let mut rig = ChainRig::new(592);
    rig.seed_chain(&store, 0).await;
    let wa = Uuid::from_u128(0xE2);
    lexeme_rows(&mut rig, &store, wa).await;
    let mut tx = store.pool().begin().await.expect("begin");
    sqlx::query("SELECT set_config('oml.tenant_id', $1, true)")
        .bind(rig.tenant_id.to_string())
        .execute(&mut *tx)
        .await
        .expect("tenant");
    sqlx::query("SET LOCAL enable_seqscan = off")
        .execute(&mut *tx)
        .await
        .expect("seqscan off");
    let token = oml_pg::token_id("deploy");
    let plan: Vec<String> = sqlx::query_scalar(&format!("EXPLAIN {}", oml_pg::bm25_postings_sql()))
        .bind(rig.tenant_id)
        .bind(vec![wa])
        .bind(vec![1_i16, 2])
        .bind(Vec::<Uuid>::new())
        .bind(vec!["deploy".to_owned()])
        .bind(vec![token])
        .bind(vec![2.0_f64])
        .bind(5.0_f64)
        .bind(10.0_f64)
        .bind(vec![token])
        .bind(Some(10_i64))
        .bind(false)
        .bind(1_i64)
        .bind(10_i64)
        .bind(1_793_000_000_000_000_i64)
        .fetch_all(&mut *tx)
        .await
        .expect("plan");
    tx.commit().await.expect("commit");
    let plan = plan.join("\n");
    eprintln!("bm25-postings plan as the serving role:\n{plan}");
    assert!(
        plan.lines()
            .any(|l| l.contains("Index Cond") && l.contains("valid_until_us <=")),
        "the expiry cut is an index condition under the policy: {plan}"
    );
    drop_dbs(&created).await;
}

// ---------------------------------------------------------------------------
// Federated recall (ADR-0072 phase 1)
// ---------------------------------------------------------------------------

/// Federated recall's phase 1 leakage and invariance laws on PostgreSQL, as
/// the serving role under row security, exactly as the double passes them
/// (ADR-0072 d13): `bm25` and `bm25-postings` at the served limits.
#[tokio::test]
async fn federated_recall_passes_the_leakage_suite() {
    if !splits().await {
        return;
    }
    let created = Mutex::new(Vec::new());
    oml_port_contracts::federation::run_federation_suite(
        || fresh_search_store(&created),
        &["bm25", "bm25-postings", "bm25-postings-time"],
    )
    .await;
    drop_dbs(&created).await;
}

/// The widen hint's laws on its precomputed signal on PostgreSQL, as the
/// serving role under row security, exactly as the double passes them
/// (ADR-0072 d8, d12; #244).
#[tokio::test]
async fn the_widen_hint_passes_its_laws_on_its_signal() {
    if !splits().await {
        return;
    }
    let created = Mutex::new(Vec::new());
    oml_port_contracts::federation::run_widen_suite(|| fresh_search_store(&created)).await;
    drop_dbs(&created).await;
}

/// The widen signal's counts equal the reference counts under limits so
/// small that the query's words are pruned: the pruned words are decided
/// over the same sums (ADR-0052 d6; #244).
#[tokio::test]
async fn the_signals_counts_equal_the_reference_counts_under_pruning() {
    if !splits().await {
        return;
    }
    let created = Mutex::new(Vec::new());
    let store = fresh_search_store(&created)
        .await
        .with_prune_limits(oml_pg::PruneLimits {
            frequent_share: 0.2,
            posting_budget: 4,
        });
    assert!(
        oml_port_contracts::federation::the_signals_counts_equal_the_reference_counts(store).await,
        "no read pruned a word under limits this small"
    );
    drop_dbs(&created).await;
}

/// Test 6 on `bm25-postings` under limits so small that a selection's
/// postings cross the posting budget: the pruned words are the reference
/// set's, so no selection moves a score (ADR-0072 d4.2, d7).
#[tokio::test]
async fn a_selection_crossing_the_posting_budget_moves_no_score() {
    if !splits().await {
        return;
    }
    let created = Mutex::new(Vec::new());
    for k in [1, 3, 10, 100] {
        let store = fresh_search_store(&created)
            .await
            .with_prune_limits(oml_pg::PruneLimits {
                frequent_share: 0.2,
                posting_budget: 4,
            });
        oml_port_contracts::federation::a_hits_score_never_depends_on_selection_at(
            store,
            "bm25-postings",
            k,
        )
        .await;
    }
    drop_dbs(&created).await;
}

/// d12's budget, measured by hand (`--ignored --nocapture`): a key reading
/// 1,000 protected workspaces, one memory each, recalls at one of them on
/// `bm25-postings` with federation off, under `scope` and under `wide` at
/// `max_sources` 8; then, for #244, the widen signal's build and its one
/// read, and `scope` with the signal held against federation off,
/// alternated; p50 and p95 of each are printed (ADR-0072 d12).
#[tokio::test]
#[ignore = "a measurement: 1,000 workspaces, several minutes"]
async fn federation_overhead_at_1000_candidates() {
    use oml_app::federation::{FederationPolicyChange, Sources};
    use oml_port_contracts::federation::{fleet_sample, fleet_world, quantile_of};
    if !splits().await {
        return;
    }
    let created = Mutex::new(Vec::new());
    let started = std::time::Instant::now();
    let (w, key) = fleet_world(fresh_search_store(&created).await, 1_000).await;
    println!("built 1,000 workspaces in {:?}", started.elapsed());
    let report = |label: &str, v: Vec<f64>| {
        println!(
            "{label}: p50 {:.1} ms, p95 {:.1} ms",
            quantile_of(v.clone(), 0.5) * 1e3,
            quantile_of(v, 0.95) * 1e3
        );
    };
    // d12's budget is the statistics reads': the counts over the 1,000
    // nodes and the expired subtraction, timed alone.
    {
        use oml_app::ports::JournalStore as _;
        let nodes: Vec<Uuid> = w
            .store
            .workspace_subtree(w.tenant, w.node("fleet"))
            .await
            .expect("the fleet")
            .into_iter()
            .map(|n| n.workspace_id)
            .collect();
        let scope = oml_app::federation::CountsScope {
            nodes,
            kinds: vec![MemoryKind::Memory, MemoryKind::DerivedFact],
            expired_at: Some(i64::MAX / 2),
            prunes: true,
        };
        let mut reads = Vec::new();
        for i in 0..41 {
            let started = std::time::Instant::now();
            w.store
                .reference_counts(
                    w.tenant,
                    &scope,
                    ["invoice retry", "fleet note", "policy"][i % 3],
                )
                .await
                .expect("the counts");
            if i > 0 {
                reads.push(started.elapsed().as_secs_f64());
            }
        }
        report("the statistics reads alone", reads);
    }
    report(
        "scope, federation on",
        fleet_sample(&w, &key, Some(Sources::Scope), 40).await,
    );
    report(
        "wide, max_sources 8",
        fleet_sample(&w, &key, Some(Sources::Wide), 40).await,
    );
    w.app
        .set_federation_policy(
            w.admin.as_str(),
            FederationPolicyChange {
                enabled: Some(false),
                ..FederationPolicyChange::default()
            },
        )
        .await
        .expect("federation off");
    report(
        "scope, federation off",
        fleet_sample(&w, &key, None, 40).await,
    );
    // #244: the widen hint read off its precomputed signal. The build, off
    // the request path; the signal's one read alone; then `scope` with the
    // signal held against federation off, alternated so drift on a shared
    // host lands on both.
    {
        use oml_app::ports::JournalStore as _;
        let fleet: Vec<Uuid> = w
            .store
            .workspace_subtree(w.tenant, w.node("fleet"))
            .await
            .expect("the fleet")
            .into_iter()
            .map(|n| n.workspace_id)
            .collect();
        let vocabulary = w
            .store
            .vocabulary_counts(
                w.tenant,
                &oml_app::federation::CountsScope {
                    nodes: fleet,
                    kinds: vec![MemoryKind::Memory, MemoryKind::DerivedFact],
                    expired_at: Some(i64::MAX / 2),
                    prunes: true,
                },
                usize::MAX,
            )
            .await
            .expect("the vocabulary")
            .expect("no cap");
        let mut reads = Vec::new();
        for i in 0..41 {
            let started = std::time::Instant::now();
            w.store
                .counts_from_vocabulary(
                    &vocabulary,
                    ["invoice retry", "fleet note", "policy"][i % 3],
                    true,
                )
                .await
                .expect("the signal's counts");
            if i > 0 {
                reads.push(started.elapsed().as_secs_f64());
            }
        }
        report("the signal's read alone", reads);
    }
    let federation = |enabled: bool| FederationPolicyChange {
        enabled: Some(enabled),
        ..FederationPolicyChange::default()
    };
    let (mut held, mut off) = (Vec::new(), Vec::new());
    for _ in 0..3 {
        w.app
            .set_federation_policy(w.admin.as_str(), federation(true))
            .await
            .expect("federation on");
        let _ = w
            .recall(&key, "invoice retry", "fleet-0", None, "bm25-postings", 10)
            .await;
        let started = std::time::Instant::now();
        assert_eq!(w.app.refresh_widen_signals().await, 1, "the signal built");
        println!(
            "the signal's build: {:.1} ms",
            started.elapsed().as_secs_f64() * 1e3
        );
        held.extend(fleet_sample(&w, &key, None, 40).await);
        w.app
            .set_federation_policy(w.admin.as_str(), federation(false))
            .await
            .expect("federation off");
        off.extend(fleet_sample(&w, &key, None, 40).await);
    }
    report(
        "scope, federation on, its widen signal held (120 runs)",
        held,
    );
    report("scope, federation off (120 runs, alternated)", off);
    println!(
        "candidate count: {:?}",
        w.app.federation_candidate_count(w.tenant, key.key_id).await
    );
    drop_dbs(&created).await;
}

// ---------------------------------------------------------------------------
// As-of reads (ADR-0059 d14 to d21)
// ---------------------------------------------------------------------------

/// The pipelines the as-of laws run on PostgreSQL: every list that reads
/// the candidate scope or is read by the scan at an instant.
const AS_OF_SEARCHES: &[&str] = &[
    "bm25-postings",
    "keyword-all",
    "keyword-any",
    "bm25",
    "bm25-trigram",
    "bm25-postings-time",
];

/// As-of reads' laws on PostgreSQL, as the serving role under row
/// security, exactly as the double passes them (ADR-0059 d21).
#[tokio::test]
async fn as_of_reads_pass_the_suite() {
    if !splits().await {
        return;
    }
    let created = Mutex::new(Vec::new());
    oml_port_contracts::as_of::run_as_of_suite(|| fresh_search_store(&created), AS_OF_SEARCHES)
        .await;
    drop_dbs(&created).await;
}

/// Who starts a memory in a user root, on PostgreSQL as the serving role
/// under row security, exactly as the double passes it (ADR-0044 d16).
#[tokio::test]
async fn user_root_writes_pass_the_suite() {
    if !splits().await {
        return;
    }
    let created = Mutex::new(Vec::new());
    oml_port_contracts::user_roots::run_user_root_write_suite(|| fresh_search_store(&created))
        .await;
    drop_dbs(&created).await;
}

/// Upload sessions on PostgreSQL as the serving role, exactly as the double
/// passes them (ADR-0004 d3, as amended 2026-11-17).
#[tokio::test]
async fn upload_sessions_pass_the_suite() {
    if !splits().await {
        return;
    }
    let created = Mutex::new(Vec::new());
    oml_port_contracts::uploads::run_upload_suite(|| fresh_store(&created)).await;
    drop_dbs(&created).await;
}

/// Workspace imports on PostgreSQL as the serving role, exactly as the
/// double passes them (ADR-0084 d6-d11, R11, I4).
#[tokio::test]
async fn imports_pass_the_suite() {
    if !splits().await {
        return;
    }
    let created = Mutex::new(Vec::new());
    oml_port_contracts::imports::run_import_suite(|| fresh_store(&created)).await;
    drop_dbs(&created).await;
}

/// The import rollback on PostgreSQL as the serving role, exactly as the
/// double passes it (ADR-0089 d2, d8; #472).
#[tokio::test]
async fn import_rollbacks_pass_the_suite() {
    if !splits().await {
        return;
    }
    let created = Mutex::new(Vec::new());
    oml_port_contracts::imports::run_import_rollback_suite(|| fresh_store(&created)).await;
    drop_dbs(&created).await;
}

/// The release ports on PostgreSQL as the serving role, exactly as the
/// double passes them (migration 0080; ADR-0085 d1, d6, d9, d13; D3).
#[tokio::test]
async fn release_ports_pass_the_suite() {
    if !splits().await {
        return;
    }
    let created = Mutex::new(Vec::new());
    oml_port_contracts::releases::run_release_suite(|| fresh_store(&created)).await;
    drop_dbs(&created).await;
}

/// Workspace export on PostgreSQL as the serving role, exactly as the double
/// passes it (ADR-0084 d2, d10; #425).
#[tokio::test]
async fn workspace_export_passes_the_suite() {
    if !splits().await {
        return;
    }
    let created = Mutex::new(Vec::new());
    oml_port_contracts::exports::run_export_suite(|| fresh_store(&created)).await;
    drop_dbs(&created).await;
}

/// An erased version is served at no instant, and no earlier version stands
/// in for it: the tip probe reads promoted versions in every state but
/// demoted (ADR-0059 d15, d20, d21, d22). The erasure fold takes a whole
/// claim, so to probe one erased version among promoted ones the owner
/// marks the row.
#[tokio::test]
async fn an_as_of_read_never_serves_a_version_erased_today_and_no_earlier_version_stands_in() {
    if !splits().await {
        return;
    }
    let created = Mutex::new(Vec::new());
    let store = fresh_search_store(&created).await;
    let db = created
        .lock()
        .expect("names lock")
        .last()
        .cloned()
        .expect("the store's database");
    oml_port_contracts::as_of::an_as_of_read_never_serves_a_version_erased_today(
        store,
        AS_OF_SEARCHES,
        |tenant, id| {
            let url = owner_url(&db);
            async move {
                let mut owner = PgConnection::connect(&url).await.expect("owner connect");
                let mut tx = owner.begin().await.expect("begin");
                sqlx::query("SELECT set_config('oml.tenant_id', $1, true)")
                    .bind(tenant.to_string())
                    .execute(&mut *tx)
                    .await
                    .expect("tenant");
                sqlx::query("UPDATE memories SET status = 'erased', is_tip = false WHERE tenant_id = $1 AND id = $2")
                    .bind(tenant)
                    .bind(id)
                    .execute(&mut *tx)
                    .await
                    .expect("erase");
                tx.commit().await.expect("commit");
            }
        },
    )
    .await;
    drop_dbs(&created).await;
}

/// The tip probe compares only leakproof operators with the row, its
/// state's `<>` included, so under row security the serving role reads
/// `memories_tip_moves` by an index condition (ADR-0059 d20, d22).
#[tokio::test]
async fn the_tip_probe_is_an_index_condition_for_the_serving_role_under_row_security() {
    if !splits().await {
        return;
    }
    let created = Mutex::new(Vec::new());
    let store = fresh_search_store(&created).await;
    let mut rig = ChainRig::new(593);
    rig.seed_chain(&store, 0).await;
    let wa = Uuid::from_u128(0xE3);
    lexeme_rows(&mut rig, &store, wa).await;
    let mut tx = store.pool().begin().await.expect("begin");
    sqlx::query("SELECT set_config('oml.tenant_id', $1, true)")
        .bind(rig.tenant_id.to_string())
        .execute(&mut *tx)
        .await
        .expect("tenant");
    sqlx::query("SET LOCAL enable_seqscan = off")
        .execute(&mut *tx)
        .await
        .expect("seqscan off");
    let plan: Vec<String> = sqlx::query_scalar(&format!(
        "EXPLAIN SELECT m.id FROM memories m WHERE m.tenant_id = $1 AND m.workspace_id = ANY($2::uuid[]) AND {}",
        oml_pg::tip_at_sql("($3)::timestamptz")
    ))
    .bind(rig.tenant_id)
    .bind(vec![wa])
    .bind("2026-10-29T12:00:00.000000Z")
    .fetch_all(&mut *tx)
    .await
    .expect("plan");
    tx.commit().await.expect("commit");
    let plan = plan.join("\n");
    eprintln!("tip probe plan as the serving role:\n{plan}");
    // The probe reads the state from the heap to skip a demoted version, so
    // it is an index scan, no longer index-only, and the planner may take
    // memories_tip_moves or the claim's version index: either is an index
    // condition on the claim, read backwards (ADR-0059 d22).
    let probe = plan
        .lines()
        .skip_while(|l| !l.contains("Index Scan Backward"))
        .take(2)
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        probe.contains("claim_key = m.claim_key") && probe.contains("Index Cond"),
        "the probe is an index condition on the claim: {plan}"
    );
    drop_dbs(&created).await;
}

/// A submit's and supersede's read of a claim key's state is an index-only
/// probe of the claim's own entries as the serving role under row security,
/// not a read of the workspace's rows: every claim key's state, every
/// version and every status included, is on `memories_claim_chain` (migration
/// 0096; #328). Equality on uuid and text is leakproof, so row security does
/// not turn the index condition into a filter.
#[tokio::test]
async fn the_claim_key_state_read_is_an_index_only_probe_of_the_claims_own_entries() {
    if !splits().await {
        return;
    }
    let created = Mutex::new(Vec::new());
    let store = fresh_search_store(&created).await;
    let mut rig = ChainRig::new(596);
    rig.seed_chain(&store, 0).await;
    let wa = Uuid::from_u128(0xE5);
    lexeme_rows(&mut rig, &store, wa).await;
    let mut tx = store.pool().begin().await.expect("begin");
    sqlx::query("SELECT set_config('oml.tenant_id', $1, true)")
        .bind(rig.tenant_id.to_string())
        .execute(&mut *tx)
        .await
        .expect("tenant");
    sqlx::query("SET LOCAL enable_seqscan = off")
        .execute(&mut *tx)
        .await
        .expect("seqscan off");
    let plan: Vec<String> = sqlx::query_scalar(&format!("EXPLAIN {}", oml_pg::CLAIM_KEY_STATE_SQL))
        .bind(rig.tenant_id)
        .bind(wa)
        .bind("a-claim-key")
        .fetch_all(&mut *tx)
        .await
        .expect("plan");
    tx.commit().await.expect("commit");
    let plan = plan.join("\n");
    eprintln!("claim-key state plan as the serving role:\n{plan}");
    assert!(
        plan.contains("Index Only Scan"),
        "the read is an index-only scan: {plan}"
    );
    let cond = plan
        .lines()
        .find(|l| l.contains("Index Cond"))
        .unwrap_or_default();
    assert!(
        cond.contains("tenant_id =")
            && cond.contains("workspace_id =")
            && cond.contains("claim_key ="),
        "the claim key is an index condition, beside the tenant and the workspace, not a filter: {plan}"
    );
    drop_dbs(&created).await;
}

/// Migration 0041 runs outside a migration transaction and commits after
/// each partition's build, so no lock outlives its own partition's build;
/// run again after it has applied, as a retry would, it changes
/// nothing and leaves the probe's index attached on every partition and
/// valid (ADR-0059 d20).
#[tokio::test]
async fn migration_0041_builds_each_partitions_index_in_its_own_transaction_and_a_second_run_changes_nothing()
 {
    let sql = MIGRATOR
        .iter()
        .find(|m| m.version == 41)
        .expect("migration 0041")
        .sql
        .to_string();
    assert!(
        sql.starts_with("-- no-transaction"),
        "0041 runs outside a transaction"
    );
    for shape in [
        "SET LOCAL lock_timeout = '5s'",
        "CREATE INDEX IF NOT EXISTS memories_tip_moves",
        "ON ONLY memories (tenant_id, workarea_id, claim_key, version)",
        "INCLUDE (promoted_at)",
        "ATTACH PARTITION",
        "CONTINUE WHEN EXISTS",
        "COMMIT;",
    ] {
        assert!(sql.contains(shape), "0041 lacks {shape:?}");
    }
    if !splits().await {
        return;
    }
    let created = Mutex::new(Vec::new());
    let (db, mut conn) = schema_through(&created, 40).await;
    let store = PgStore::connect(&serving_url(&db))
        .await
        .expect("connect")
        .with_owner_url(&owner_url(&db));
    let mut rig = ChainRig::new(594);
    rig.seed_chain(&store, 0).await;
    store
        .migrate(&owner_url(&db))
        .await
        .expect("0041 applies over a database with a tenant partition");
    // A retry runs the file again over what it already built.
    let mut owner = PgConnection::connect(&owner_url(&db))
        .await
        .expect("owner connect");
    // 0047 renamed the column 0041 indexes, so the retry reads it under its
    // current name (ADR-0091 d6).
    owner
        .execute(sql.replace("workarea_id", "workspace_id").as_str())
        .await
        .expect("a second run of 0041 changes nothing and fails nothing");
    drop(owner);
    let partitions: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM pg_inherits WHERE inhparent = 'memories'::regclass",
    )
    .fetch_one(&mut conn)
    .await
    .expect("partitions");
    assert!(partitions >= 1, "the seeded tenant has a partition");
    let (attached, valid): (i64, bool) = sqlx::query_as(
        "SELECT (SELECT count(*) FROM pg_inherits WHERE inhparent = 'memories_tip_moves'::regclass), \
                (SELECT indisvalid FROM pg_index WHERE indexrelid = 'memories_tip_moves'::regclass)",
    )
    .fetch_one(&mut conn)
    .await
    .expect("index");
    assert_eq!(attached, partitions, "one attached per partition");
    assert!(valid, "valid once every partition's is attached");
    drop(conn);
    drop_dbs(&created).await;
}

/// Migration 0042 applies beside an open write and an open read of
/// `idempotency`, waiting on neither, and gives the serving role UPDATE of a
/// claim's outcome and time and DELETE, and nothing more (ADR-0070 d5;
/// #233).
#[tokio::test]
async fn migration_0042_applies_beside_an_open_write_and_read_of_idempotency_without_waiting() {
    let sql = MIGRATOR
        .iter()
        .find(|m| m.version == 42)
        .expect("migration 0042")
        .sql
        .to_string();
    assert!(
        sql.contains("SET LOCAL lock_timeout = '5s'"),
        "0042 bounds its wait"
    );
    if !splits().await {
        return;
    }
    let created = Mutex::new(Vec::new());
    let (db, mut conn) = schema_through(&created, 41).await;
    let store = PgStore::connect(&serving_url(&db))
        .await
        .expect("connect")
        .with_owner_url(&owner_url(&db));
    let mut rig = ChainRig::new(595);
    rig.seed_chain(&store, 0).await;
    let mut writer = PgConnection::connect(&owner_url(&db))
        .await
        .expect("connect");
    let mut write = writer.begin().await.expect("begin");
    sqlx::query("SELECT set_config('oml.tenant_id', $1, true)")
        .bind(rig.tenant_id.to_string())
        .execute(&mut *write)
        .await
        .expect("tenant");
    sqlx::query(
        "INSERT INTO idempotency (tenant_id, key, request_digest, response, committed_at) \
         VALUES ($1, 'open-write', 'd', '{}', now())",
    )
    .bind(rig.tenant_id)
    .execute(&mut *write)
    .await
    .expect("an open write");
    let mut reader = PgConnection::connect(&owner_url(&db))
        .await
        .expect("connect");
    let mut read = reader.begin().await.expect("begin");
    sqlx::query("SELECT count(*) FROM idempotency")
        .execute(&mut *read)
        .await
        .expect("an open read");
    // 0042 alone applies under the open write and read: a later migration
    // that alters tenants, as 0054 does, waits for the write's key lock by
    // design, so it is not part of what this law asserts.
    let m42 = MIGRATOR
        .iter()
        .find(|m| m.version == 42)
        .expect("migration 0042");
    tokio::time::timeout(std::time::Duration::from_secs(3), conn.apply(m42))
        .await
        .expect("0042 waits on neither the write nor the read")
        .expect("0042 applies");
    let applied: bool = sqlx::query_scalar(
        "SELECT coalesce(bool_or(version = 42), false) FROM _sqlx_migrations WHERE success",
    )
    .fetch_one(&mut conn)
    .await
    .expect("versions");
    assert!(applied, "0042 applied while both were open");
    write.commit().await.expect("the write commits");
    read.commit().await.expect("the read ends");
    let privileges: (bool, bool, bool, bool, bool, bool) = sqlx::query_as(
        "SELECT has_column_privilege($1, 'idempotency', 'response', 'UPDATE'), \
                has_column_privilege($1, 'idempotency', 'committed_at', 'UPDATE'), \
                has_column_privilege($1, 'idempotency', 'request_digest', 'UPDATE'), \
                has_column_privilege($1, 'idempotency', 'key', 'UPDATE'), \
                has_table_privilege($1, 'idempotency', 'DELETE'), \
                has_table_privilege($1, 'idempotency', 'TRUNCATE')",
    )
    .bind(format!("{db}_serving"))
    .fetch_one(&mut conn)
    .await
    .expect("privileges");
    assert_eq!(
        privileges,
        (true, true, false, false, true, false),
        "a claim's outcome and time are written, never its key or digest"
    );
    drop(conn);
    drop_dbs(&created).await;
}

/// A promoted version with no `promoted_at`, as a row folded before 0005
/// can be, is counted for doctor and served at no instant (ADR-0059 d16).
#[tokio::test]
async fn a_promoted_version_without_promoted_at_is_counted_for_doctor_and_served_at_no_instant() {
    if !splits().await {
        return;
    }
    let created = Mutex::new(Vec::new());
    let store = fresh_search_store(&created).await;
    let db = created
        .lock()
        .expect("names lock")
        .last()
        .cloned()
        .expect("the store's database");
    let w = oml_port_contracts::as_of::AsOfWorld::new(store.clone(), &["bm25"]).await;
    let v1 = w.promote(w.home, "legacy", "a legacy pager note").await;
    let mut owner = PgConnection::connect(&owner_url(&db))
        .await
        .expect("owner connect");
    let mut tx = owner.begin().await.expect("begin");
    sqlx::query("SELECT set_config('oml.tenant_id', $1, true)")
        .bind(w.tenant.to_string())
        .execute(&mut *tx)
        .await
        .expect("tenant");
    sqlx::query("UPDATE memories SET promoted_at = NULL WHERE tenant_id = $1 AND id = $2")
        .bind(w.tenant)
        .bind(v1)
        .execute(&mut *tx)
        .await
        .expect("legacy row");
    tx.commit().await.expect("commit");
    let counts = store
        .valid_time_counts(w.tenant, i64::MAX)
        .await
        .expect("counts")
        .expect("served");
    assert_eq!(counts.untimed, 1, "doctor counts it");
    let at = w.instant();
    assert!(
        w.hits(
            &w.reader,
            "legacy pager",
            oml_app::search::Pipeline::Bm25,
            Some(&at),
            false
        )
        .await
        .is_empty(),
        "an as-of read never serves it"
    );
    drop_dbs(&created).await;
}

/// 0041 builds the partitions in name order, committing each: when the
/// second tenant's partition is locked past the 5 s wait, the run fails
/// with the first partition's index attached and valid and no other copy
/// left behind, and a run once the lock is gone completes the parent's
/// index (ADR-0059 d20).
#[tokio::test]
async fn migration_0041_fails_on_a_locked_partition_keeping_the_ones_it_committed_and_a_rerun_completes()
 {
    if !splits().await {
        return;
    }
    let created = Mutex::new(Vec::new());
    let (db, mut conn) = schema_through(&created, 40).await;
    let store = PgStore::connect(&serving_url(&db))
        .await
        .expect("connect")
        .with_owner_url(&owner_url(&db));
    for seed in [595, 596] {
        ChainRig::new(seed).seed_chain(&store, 0).await;
    }
    let parts: Vec<String> = sqlx::query_scalar(
        "SELECT inhrelid::regclass::text FROM pg_inherits \
         WHERE inhparent = 'memories'::regclass ORDER BY inhrelid::regclass::text",
    )
    .fetch_all(&mut conn)
    .await
    .expect("partitions");
    assert_eq!(parts.len(), 2, "two tenants, two partitions: {parts:?}");
    // Another session holds a lock CREATE INDEX's SHARE lock waits behind,
    // on the partition the loop reaches second.
    let mut holder = PgConnection::connect(&owner_url(&db))
        .await
        .expect("holder connect");
    let mut held = holder.begin().await.expect("begin");
    sqlx::query(&format!("LOCK TABLE {} IN ROW EXCLUSIVE MODE", parts[1]))
        .execute(&mut *held)
        .await
        .expect("hold the second partition");
    assert!(
        store.migrate(&owner_url(&db)).await.is_err(),
        "0041 fails once the second partition's lock wait passes 5 s"
    );
    let (attached, copies, parent_valid) = tip_moves_state(&mut conn).await;
    assert_eq!(
        attached,
        vec![(parts[0].clone(), true)],
        "the first partition's index committed, attached and valid"
    );
    assert_eq!(
        copies, 1,
        "the locked partition's build left no index behind"
    );
    assert!(
        !parent_valid,
        "the parent's index waits for every partition"
    );
    held.rollback().await.expect("release");
    drop(holder);
    store
        .migrate(&owner_url(&db))
        .await
        .expect("the rerun completes");
    let (attached, copies, parent_valid) = tip_moves_state(&mut conn).await;
    assert_eq!(
        attached,
        parts.iter().map(|p| (p.clone(), true)).collect::<Vec<_>>(),
        "every partition's index attached and valid"
    );
    assert_eq!(copies, 2);
    assert!(parent_valid, "the parent's index is valid once complete");
    drop(conn);
    drop_dbs(&created).await;
}

/// 0041's index state: each attached partition copy with its validity, the
/// copies on the partitions, attached or not, and whether the parent's is
/// valid.
async fn tip_moves_state(conn: &mut PgConnection) -> (Vec<(String, bool)>, i64, bool) {
    let attached: Vec<(String, bool)> = sqlx::query_as(
        "SELECT x.indrelid::regclass::text, x.indisvalid FROM pg_inherits i \
         JOIN pg_index x ON x.indexrelid = i.inhrelid \
         WHERE i.inhparent = 'memories_tip_moves'::regclass ORDER BY 1",
    )
    .fetch_all(&mut *conn)
    .await
    .expect("attached");
    let copies: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM pg_index x JOIN pg_class c ON c.oid = x.indexrelid \
         JOIN pg_inherits p ON p.inhrelid = x.indrelid AND p.inhparent = 'memories'::regclass \
         WHERE c.relname LIKE '%tip_moves%'",
    )
    .fetch_one(&mut *conn)
    .await
    .expect("copies");
    let parent_valid: bool = sqlx::query_scalar(
        "SELECT indisvalid FROM pg_index WHERE indexrelid = 'memories_tip_moves'::regclass",
    )
    .fetch_one(&mut *conn)
    .await
    .expect("parent");
    (attached, copies, parent_valid)
}

// ---------------------------------------------------------------------------
// The scan's rule set and findings list (migrations 0038, 0043; ADR-0074)
// ---------------------------------------------------------------------------

/// A held version a database at 0037 stored, before the rule set was
/// stamped, reads `oml-scan/1` once 0038 runs, so it stays its author's in
/// an in-progress scope until the recording rescan reads it (ADR-0074 d18
/// phase 1, d28).
#[tokio::test]
async fn the_migration_marks_every_existing_version_scanned_under_oml_scan_1() {
    if !splits().await {
        return;
    }
    let created = Mutex::new(Vec::new());
    let (db, conn) = schema_through(&created, 37).await;
    drop(conn);
    let store = PgStore::connect(&serving_url(&db))
        .await
        .expect("connect")
        .with_owner_url(&owner_url(&db));
    let (seed_db, seed) = seed_store(&created).await;
    let mut rig = ChainRig::new(380);
    rig.seed_chain(&seed, 0).await;
    let wa = Uuid::from_u128(0x380A);
    let key = Uuid::from_u128(0x380B);
    let ids = [Uuid::from_u128(0x380C), Uuid::from_u128(0x380D)];
    for (n, id) in ids.iter().enumerate() {
        rig.commit(
            &seed,
            event_types::SUBMISSION_REMEMBER,
            json!({ "artifact_id": id.to_string() }),
            MetadataFold::MemoryHeld {
                imported: None,
                memory: MemoryRecord {
                    scan_finding: (n == 0).then(|| {
                        "injection.override: ignore-instructions at /body line 1".to_owned()
                    }),
                    ..held_memory(rig.tenant_id, wa, *id, "wanda", key, "stored at 0037")
                },
                enqueue: true,
                findings: Box::default(),
            },
            None,
        )
        .await
        .expect("a version stored at 0037");
    }
    seed_before_rename(&seed_db, &db, &store).await;
    store
        .migrate(&owner_url(&db))
        .await
        .expect("0038 and later apply");
    for id in ids {
        let row = store
            .memory(rig.tenant_id, id)
            .await
            .expect("read")
            .expect("the row");
        assert_eq!(row.scanned_under.as_deref(), Some("oml-scan/1"), "{id}");
    }
    drop_dbs(&created).await;
}

/// 0043 lists each finding a `scan_finding` stored at 0041 names as one
/// finding recorded by admission, under the rule set the version was
/// scanned under and the seq of the event that admitted it, its field and
/// line read from the stored text, which is kept, and adds none for a
/// version with no finding; doctor's unlisted count is then zero
/// (ADR-0074 d23).
#[tokio::test]
async fn migration_0043_lists_each_finding_a_stored_scan_finding_names_as_an_admission_finding() {
    if !splits().await {
        return;
    }
    let created = Mutex::new(Vec::new());
    let (db, conn) = schema_through(&created, 41).await;
    drop(conn);
    let store = PgStore::connect(&serving_url(&db))
        .await
        .expect("connect")
        .with_owner_url(&owner_url(&db));
    let (seed_db, seed) = seed_store(&created).await;
    let mut rig = ChainRig::new(430);
    rig.seed_chain(&seed, 0).await;
    let wa = Uuid::from_u128(0x430A);
    let key = Uuid::from_u128(0x430B);
    let flagged = Uuid::from_u128(0x430C);
    let clean = Uuid::from_u128(0x430D);
    let stored = "injection.override: ignore-instructions at /body line 3; unicode.bidi: bidi-control at /body line 1";
    let receipt = rig
        .commit(
            &seed,
            event_types::SUBMISSION_REMEMBER,
            json!({ "artifact_id": flagged.to_string() }),
            MetadataFold::MemoryHeld {
                imported: None,
                memory: MemoryRecord {
                    scan_finding: Some(stored.to_owned()),
                    scanned_under: Some("oml-scan/1.1".to_owned()),
                    ..held_memory(rig.tenant_id, wa, flagged, "wanda", key, "flagged")
                },
                enqueue: true,
                findings: Box::default(),
            },
            None,
        )
        .await
        .expect("a flagged version stored at 0041");
    rig.commit(
        &seed,
        event_types::SUBMISSION_REMEMBER,
        json!({ "artifact_id": clean.to_string() }),
        MetadataFold::MemoryHeld {
            imported: None,
            memory: MemoryRecord {
                claim_key: "clean".to_owned(),
                scanned_under: Some("oml-scan/1.1".to_owned()),
                ..held_memory(rig.tenant_id, wa, clean, "wanda", key, "clean")
            },
            enqueue: true,
            findings: Box::default(),
        },
        None,
    )
    .await
    .expect("a clean version stored at 0041");
    seed_before_rename(&seed_db, &db, &store).await;
    store
        .migrate(&owner_url(&db))
        .await
        .expect("0043 applies over a database at 0041");
    assert_eq!(
        store
            .scan_findings(rig.tenant_id, &[flagged, clean])
            .await
            .expect("scan_findings"),
        vec![
            (
                flagged,
                oml_app::types::VersionFinding {
                    class: "injection.override".to_owned(),
                    rule: "ignore-instructions".to_owned(),
                    verdict: oml_app::types::FindingVerdict::Hold,
                    rule_set: Some("oml-scan/1.1".to_owned()),
                    field: Some("/body".to_owned()),
                    line: Some(3),
                    via: None,
                    span: None,
                    found_by: oml_app::types::FoundBy::Admission,
                    event_seq: Some(receipt.seq),
                    migrated_from: Some(stored.to_owned()),
                },
            ),
            (
                flagged,
                oml_app::types::VersionFinding {
                    class: "unicode.bidi".to_owned(),
                    rule: "bidi-control".to_owned(),
                    verdict: oml_app::types::FindingVerdict::Hold,
                    rule_set: Some("oml-scan/1.1".to_owned()),
                    field: Some("/body".to_owned()),
                    line: Some(1),
                    via: None,
                    span: None,
                    found_by: oml_app::types::FoundBy::Admission,
                    event_seq: Some(receipt.seq),
                    migrated_from: Some(stored.to_owned()),
                },
            )
        ]
    );
    assert_eq!(
        store
            .scan_backlog(rig.tenant_id, Some("oml-scan/1.1"))
            .await
            .expect("backlog")
            .findings_unlisted,
        0
    );
    drop_dbs(&created).await;
}

/// What 0043 migrates, a later `oml admin rescan --record-held` does not
/// list again: each class and rule appears once per version, whether the
/// stored text named its field (`/body line 3`, `/body line 1 at title`) or
/// not, and a stored refuse-class finding keeps the refuse verdict
/// (ADR-0074 d14, d23).
#[tokio::test]
async fn a_recording_rescan_after_migration_0043_lists_each_migrated_finding_once() {
    use oml_app::ports::RecordedVersion;
    use oml_app::types::{FindingVerdict, FoundBy, VersionFinding};
    if !splits().await {
        return;
    }
    let created = Mutex::new(Vec::new());
    let (db, conn) = schema_through(&created, 41).await;
    drop(conn);
    let store = PgStore::connect(&serving_url(&db))
        .await
        .expect("connect")
        .with_owner_url(&owner_url(&db));
    let (seed_db, seed) = seed_store(&created).await;
    let mut rig = ChainRig::new(431);
    rig.seed_chain(&seed, 0).await;
    let wa = Uuid::from_u128(0x431A);
    let key = Uuid::from_u128(0x431B);
    let stored = [
        (
            Uuid::from_u128(0x431C),
            "injection.override: ignore-instructions at /body line 3",
        ),
        (
            Uuid::from_u128(0x431D),
            "injection.role: persona-switch at /body line 1 at title",
        ),
        (
            Uuid::from_u128(0x431E),
            "secret.api_token: github-token at /body line 2",
        ),
        (Uuid::from_u128(0x431F), "marker finding: body matches it"),
    ];
    for (id, text) in stored {
        rig.commit(
            &seed,
            event_types::SUBMISSION_REMEMBER,
            json!({ "artifact_id": id.to_string() }),
            MetadataFold::MemoryHeld {
                imported: None,
                memory: MemoryRecord {
                    claim_key: format!("c-{}", id.simple()),
                    scan_finding: Some(text.to_owned()),
                    scanned_under: Some("oml-scan/1.1".to_owned()),
                    ..held_memory(rig.tenant_id, wa, id, "wanda", key, "stored at 0041")
                },
                enqueue: true,
                findings: Box::default(),
            },
            None,
        )
        .await
        .expect("a version stored at 0041");
    }
    seed_before_rename(&seed_db, &db, &store).await;
    store
        .migrate(&owner_url(&db))
        .await
        .expect("0043 applies over a database at 0041");
    let found = |class: &str, rule: &str, field: &str, line: u32, veto: bool| VersionFinding {
        class: class.to_owned(),
        rule: rule.to_owned(),
        verdict: if veto {
            FindingVerdict::Refuse
        } else {
            FindingVerdict::Hold
        },
        rule_set: Some("oml-scan/1.1".to_owned()),
        field: Some(field.to_owned()),
        line: Some(line),
        via: Some("raw".to_owned()),
        span: Some((0, 4)),
        found_by: FoundBy::Rescan,
        event_seq: None,
        migrated_from: None,
    };
    rig.commit(
        &store,
        event_types::SCAN_FINDINGS_RECORDED,
        json!({}),
        MetadataFold::FindingsRecorded {
            scanned_under: Some("oml-scan/1.1".to_owned()),
            versions: vec![
                RecordedVersion {
                    memory_id: stored[0].0,
                    summary: None,
                    findings: vec![found(
                        "injection.override",
                        "ignore-instructions",
                        "/body",
                        3,
                        false,
                    )],
                },
                RecordedVersion {
                    memory_id: stored[1].0,
                    summary: None,
                    findings: vec![found(
                        "injection.role",
                        "persona-switch",
                        "/title",
                        1,
                        false,
                    )],
                },
                RecordedVersion {
                    memory_id: stored[2].0,
                    summary: None,
                    findings: vec![found("secret.api_token", "github-token", "/body", 2, true)],
                },
                RecordedVersion {
                    memory_id: stored[3].0,
                    summary: None,
                    findings: vec![found(
                        "marker finding",
                        "body matches it",
                        "/body",
                        1,
                        false,
                    )],
                },
            ],
        },
        None,
    )
    .await
    .expect("the recording rescan");
    let ids: Vec<Uuid> = stored.iter().map(|(id, _)| *id).collect();
    let list = store
        .scan_findings(rig.tenant_id, &ids)
        .await
        .expect("scan_findings");
    type Seen<'a> = (
        Uuid,
        &'a str,
        &'a str,
        Option<&'a str>,
        FindingVerdict,
        FoundBy,
    );
    let seen: Vec<Seen<'_>> = list
        .iter()
        .map(|(id, f)| {
            (
                *id,
                f.class.as_str(),
                f.rule.as_str(),
                f.field.as_deref(),
                f.verdict,
                f.found_by,
            )
        })
        .collect();
    assert_eq!(
        seen,
        vec![
            (
                ids[0],
                "injection.override",
                "ignore-instructions",
                Some("/body"),
                FindingVerdict::Hold,
                FoundBy::Admission
            ),
            (
                ids[1],
                "injection.role",
                "persona-switch",
                Some("/title"),
                FindingVerdict::Hold,
                FoundBy::Admission
            ),
            (
                ids[2],
                "secret.api_token",
                "github-token",
                Some("/body"),
                FindingVerdict::Refuse,
                FoundBy::Admission
            ),
            (
                ids[3],
                "marker finding",
                "body matches it",
                None,
                FindingVerdict::Hold,
                FoundBy::Admission
            ),
        ],
        "one finding per class and rule; the migrated one stays"
    );
    drop_dbs(&created).await;
}

/// 0043 lists every finding a stored text names, not its first alone, and
/// places each where the text says: a body reason of several findings is
/// all `/body`; a rescan's text carries a view after each finding it found
/// in one; admission's derived scan wrote the view after the last finding
/// only (the `and N more` tail included), so one view suffix on the last
/// of several, or on the tail, places none of them; nor does a text a
/// document key holding `; ` split, whose stray part names nothing. A
/// later recording rescan then lists no finding twice, and a placeless
/// finding stands for one place only: the rescan's second place of the same
/// rule is listed (ADR-0074 d23).
#[tokio::test]
async fn migration_0043_places_every_finding_of_a_stored_text_and_a_recording_rescan_lists_none_twice()
 {
    use oml_app::ports::RecordedVersion;
    use oml_app::types::{FindingVerdict, FoundBy, VersionFinding};
    if !splits().await {
        return;
    }
    let created = Mutex::new(Vec::new());
    let (db, conn) = schema_through(&created, 41).await;
    drop(conn);
    let store = PgStore::connect(&serving_url(&db))
        .await
        .expect("connect")
        .with_owner_url(&owner_url(&db));
    let (seed_db, seed) = seed_store(&created).await;
    let mut rig = ChainRig::new(432);
    rig.seed_chain(&seed, 0).await;
    let wa = Uuid::from_u128(0x432A);
    let key = Uuid::from_u128(0x432B);
    let body = Uuid::from_u128(0x432C);
    let title = Uuid::from_u128(0x432D);
    let rescanned = Uuid::from_u128(0x432E);
    let placeless = Uuid::from_u128(0x432F);
    let many = Uuid::from_u128(0x4330);
    let split_key = Uuid::from_u128(0x4331);
    let five: Vec<String> = (1..=5)
        .map(|n| format!("injection.override: rule-{n} at /body line {n}"))
        .collect();
    let many_text = format!("{}; and 2 more at title", five.join("; "));
    let stored = [
        (many, many_text.as_str()),
        (
            split_key,
            "injection.override: ignore-instructions at /body line 1 at a; b",
        ),
        (
            body,
            "injection.override: ignore-instructions at /body line 1; \
             unicode.bidi: bidi-control at /body line 4; and 2 more",
        ),
        (
            title,
            "injection.override: ignore-instructions at /body line 1; \
             injection.role: persona-switch at /body line 1 at title",
        ),
        (
            rescanned,
            "injection.override: ignore-instructions at /body line 2; \
             injection.role: chat-template at /body line 1 at spec.note; \
             unicode.bidi: bidi-control at /body line 1 at title",
        ),
        (placeless, "marker finding: body matches it"),
    ];
    for (id, text) in stored {
        rig.commit(
            &seed,
            event_types::SUBMISSION_REMEMBER,
            json!({ "artifact_id": id.to_string() }),
            MetadataFold::MemoryHeld {
                imported: None,
                memory: MemoryRecord {
                    claim_key: format!("c-{}", id.simple()),
                    scan_finding: Some(text.to_owned()),
                    scanned_under: Some("oml-scan/1.1".to_owned()),
                    ..held_memory(rig.tenant_id, wa, id, "wanda", key, "stored at 0041")
                },
                enqueue: true,
                findings: Box::default(),
            },
            None,
        )
        .await
        .expect("a version stored at 0041");
    }
    seed_before_rename(&seed_db, &db, &store).await;
    store
        .migrate(&owner_url(&db))
        .await
        .expect("0043 applies over a database at 0041");
    type Row = (Uuid, String, Option<String>, Option<u32>, FoundBy);
    let read = |list: Vec<(Uuid, VersionFinding)>| -> Vec<Row> {
        list.into_iter()
            .map(|(id, f)| (id, f.rule, f.field, f.line, f.found_by))
            .collect()
    };
    let s = |v: &str| Some(v.to_owned());
    let migrated: Vec<Row> = vec![
        (
            body,
            "ignore-instructions".into(),
            s("/body"),
            Some(1),
            FoundBy::Admission,
        ),
        (
            body,
            "bidi-control".into(),
            s("/body"),
            Some(4),
            FoundBy::Admission,
        ),
        (
            title,
            "ignore-instructions".into(),
            None,
            None,
            FoundBy::Admission,
        ),
        (
            title,
            "persona-switch".into(),
            None,
            None,
            FoundBy::Admission,
        ),
        (
            rescanned,
            "ignore-instructions".into(),
            s("/body"),
            Some(2),
            FoundBy::Admission,
        ),
        (
            rescanned,
            "chat-template".into(),
            s("/body/spec/note"),
            Some(1),
            FoundBy::Admission,
        ),
        (
            rescanned,
            "bidi-control".into(),
            s("/title"),
            Some(1),
            FoundBy::Admission,
        ),
        (
            placeless,
            "body matches it".into(),
            None,
            None,
            FoundBy::Admission,
        ),
        (
            split_key,
            "ignore-instructions".into(),
            None,
            None,
            FoundBy::Admission,
        ),
    ];
    let mut migrated = migrated;
    for n in 1..=5 {
        migrated.push((many, format!("rule-{n}"), None, None, FoundBy::Admission));
    }
    let ids = [body, title, rescanned, placeless, many, split_key];
    let mut before = read(
        store
            .scan_findings(rig.tenant_id, &ids)
            .await
            .expect("read"),
    );
    let mut want = migrated.clone();
    before.sort_by(|a, b| (a.0, &a.1).cmp(&(b.0, &b.1)));
    want.sort_by(|a, b| (a.0, &a.1).cmp(&(b.0, &b.1)));
    assert_eq!(
        before, want,
        "every finding of each stored text, placed as its text says"
    );

    let found = |class: &str, rule: &str, field: &str| VersionFinding {
        class: class.to_owned(),
        rule: rule.to_owned(),
        verdict: FindingVerdict::Hold,
        rule_set: Some("oml-scan/1.1".to_owned()),
        field: Some(field.to_owned()),
        line: Some(1),
        via: Some("raw".to_owned()),
        span: Some((0, 4)),
        found_by: FoundBy::Rescan,
        event_seq: None,
        migrated_from: None,
    };
    let recorded = |memory_id: Uuid, findings: Vec<VersionFinding>| RecordedVersion {
        memory_id,
        summary: None,
        findings,
    };
    rig.commit(
        &store,
        event_types::SCAN_FINDINGS_RECORDED,
        json!({}),
        MetadataFold::FindingsRecorded {
            scanned_under: Some("oml-scan/1.1".to_owned()),
            versions: vec![
                recorded(
                    body,
                    vec![
                        found("injection.override", "ignore-instructions", "/body"),
                        found("unicode.bidi", "bidi-control", "/body"),
                    ],
                ),
                recorded(
                    title,
                    vec![
                        found("injection.override", "ignore-instructions", "/title"),
                        found("injection.role", "persona-switch", "/title"),
                    ],
                ),
                recorded(
                    rescanned,
                    vec![
                        found("injection.override", "ignore-instructions", "/body"),
                        found("injection.role", "chat-template", "/body/spec/note"),
                        found("unicode.bidi", "bidi-control", "/title"),
                    ],
                ),
                recorded(
                    many,
                    (1..=7)
                        .map(|n| found("injection.override", &format!("rule-{n}"), "/title"))
                        .collect(),
                ),
                recorded(
                    split_key,
                    vec![found(
                        "injection.override",
                        "ignore-instructions",
                        "/body/a; b",
                    )],
                ),
                recorded(
                    placeless,
                    vec![
                        found("marker finding", "body matches it", "/body"),
                        found("marker finding", "body matches it", "/title"),
                    ],
                ),
            ],
        },
        None,
    )
    .await
    .expect("the recording rescan");
    let mut after = read(
        store
            .scan_findings(rig.tenant_id, &ids)
            .await
            .expect("read"),
    );
    let mut want = migrated;
    want.push((
        placeless,
        "body matches it".into(),
        s("/title"),
        Some(1),
        FoundBy::Rescan,
    ));
    // The two findings the stored text counted but did not name.
    for n in 6..=7 {
        want.push((
            many,
            format!("rule-{n}"),
            s("/title"),
            Some(1),
            FoundBy::Rescan,
        ));
    }
    after.sort_by(|a, b| (a.0, &a.1, &a.2).cmp(&(b.0, &b.1, &b.2)));
    want.sort_by(|a, b| (a.0, &a.1, &a.2).cmp(&(b.0, &b.1, &b.2)));
    assert_eq!(
        after, want,
        "no finding twice; the placeless one stands for one place, and the second is listed"
    );
    drop_dbs(&created).await;
}

// ---------------------------------------------------------------------------
// Usage metering's fill (migration 0045; ADR-0071)
// ---------------------------------------------------------------------------

/// 0045 fills each account's counters from the rows a database at 0043
/// stored, by ADR-0071 d2's definitions: live chains it started, a rejected
/// one left out; the bytes of every version it wrote, the rejected one's
/// included; its live keys, a revoked one left out; its open connections;
/// and its writes on the day each version was stored. A tenant key's rows
/// make no account. The drift report is then empty, the next commit moves
/// the filled counters, and a commit past a limit the stored rows already
/// reach is refused (ADR-0071 d3, Consequences).
#[tokio::test]
async fn migration_0045_fills_each_accounts_meters_from_the_rows_stored_before_it_and_leaves_no_drift()
 {
    use oml_app::domain::signup::{Quota, QuotaReached, Quotas};
    use oml_app::domain::usage::Month;
    use oml_app::ports::Ceiling;
    if !splits().await {
        return;
    }
    let created = Mutex::new(Vec::new());
    let (db, conn) = schema_through(&created, 43).await;
    drop(conn);
    let store = PgStore::connect(&serving_url(&db))
        .await
        .expect("connect")
        .with_owner_url(&owner_url(&db));
    let (seed_db, seed) = seed_store(&created).await;
    let mut rig = ChainRig::new(440);
    rig.seed_chain(&seed, 0).await;
    let t = rig.tenant_id;
    let universe = workspace_record(t, Uuid::from_u128(0x4400), None, "universe");
    let root = oml_app::types::WorkspaceRecord {
        user_root: true,
        ..workspace_record(
            t,
            Uuid::from_u128(0x4401),
            Some(universe.workspace_id),
            "ada",
        )
    };
    let crew = workspace_record(
        t,
        Uuid::from_u128(0x4402),
        Some(universe.workspace_id),
        "crew",
    );
    for w in [universe, root.clone(), crew.clone()] {
        rig.create_workspace(&seed, w).await;
    }
    let account = root.workspace_id;
    let (ada_key, old_key, tenant_key) = (
        Uuid::from_u128(0x4410),
        Uuid::from_u128(0x4411),
        Uuid::from_u128(0x4412),
    );
    for (key_id, user) in [
        (ada_key, Some(account)),
        (old_key, Some(account)),
        (tenant_key, None),
    ] {
        rig.issue_key(
            &seed,
            KeyRecord {
                user,
                ..key_record(t, key_id, Role::Contributor, None)
            },
        )
        .await;
    }
    rig.revoke_key(&seed, old_key).await.expect("revoke");
    // The versions are stored now, so the fill's 62 days and this month
    // hold them whenever the suite runs.
    let now = EventTime::from_unix_micros(
        i64::try_from(
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("after the epoch")
                .as_micros(),
        )
        .expect("fits"),
    )
    .expect("a time");
    let version = |n: u128, wa: Uuid, key: Uuid, body: &str| MemoryRecord {
        claim_key: format!("claim-{n}"),
        created_at: now.clone(),
        ..held_memory(t, wa, Uuid::from_u128(0x4420 + n), "ada", key, body)
    };
    let (kept, rejected, approved, crews) = (
        version(1, account, ada_key, "first fact"),
        version(2, account, ada_key, "second fact"),
        version(3, account, ada_key, "third"),
        version(4, crew.workspace_id, tenant_key, "a crew's fact"),
    );
    for memory in [&kept, &rejected, &approved, &crews] {
        rig.commit(
            &seed,
            event_types::SUBMISSION_REMEMBER,
            json!({ "artifact_id": memory.memory_id.to_string() }),
            MetadataFold::MemoryHeld {
                imported: None,
                memory: memory.clone(),
                enqueue: true,
                findings: Box::default(),
            },
            None,
        )
        .await
        .expect("a version stored at 0043");
    }
    reject(&mut rig, &seed, rejected.memory_id)
        .await
        .expect("reject");
    rig.commit(
        &seed,
        event_types::LIFECYCLE_PROMOTE,
        json!({ "artifact_id": approved.memory_id.to_string() }),
        // Seeded at the full schema, which keeps an approval; the copy into
        // the schema at 0043 keeps none (ADR-0077 d6; ADR-0091 d6).
        MetadataFold::MemoryPromoted {
            memory_id: approved.memory_id,
            approval: Some(oml_port_contracts::fixture_approval()),
        },
        None,
    )
    .await
    .expect("promote");
    // An open connection of a connector key of the account.
    let connector = KeyRecord {
        user: Some(account),
        ..connector_key(t, Uuid::from_u128(0x4413))
    };
    rig.issue_key(&seed, connector.clone()).await;
    let (code, connection) = (Uuid::from_u128(0x4430), Uuid::from_u128(0x4431));
    rig.mint_code(&seed, connect_code(code, connector.key_id), None)
        .await
        .expect("mint");
    let spent_at = EventTime::parse("2026-10-29T13:00:20.000000Z").expect("fixture time");
    assert!(seed.spend_code(t, code, &spent_at).await.expect("redeem"));
    seed.authorization_insert(authorization_request(t, connector.key_id, code, connection))
        .await
        .expect("request");
    seed.connection_connect(&handle_hash(connection), connect_grant(connection))
        .await
        .expect("connect");
    rig.commit(
        &seed,
        event_types::CONNECTION_OPENED,
        json!({
            "connection_id": connection.to_string(),
            "replaces_connection_id": Value::Null,
        }),
        MetadataFold::ConnectionOpened {
            connection_id: connection,
            replaces: None,
            auth_code_hash: auth_code_hash(connection),
            tokens: token_pair(connection),
        },
        None,
    )
    .await
    .expect("the connection opens at 0043");

    seed_before_rename(&seed_db, &db, &store).await;
    store
        .migrate(&owner_url(&db))
        .await
        .expect("0045 applies over a database at 0043");

    let usage = store.user_usage(t, account, &now).await.expect("usage");
    assert_eq!(
        usage,
        oml_app::types::UserUsage {
            memories: 2,
            text_bytes: ("first fact".len() + "second fact".len() + "third".len()) as u64,
            writes: 3,
            recalls: 0,
            keys: 2,
            connections: 1,
            workspaces: 0,
            test_runs: 0,
        },
        "the held and the promoted chain, every version's bytes, three writes, the live key and the connector key, its open connection"
    );
    let accounts = store
        .usage_accounts(t, Month::of(&now))
        .await
        .expect("accounts");
    assert_eq!(
        accounts.iter().map(|a| a.user_root).collect::<Vec<_>>(),
        vec![account],
        "a tenant key's rows make no account"
    );
    assert_eq!(
        store.usage_drift(t, Month::of(&now)).await.expect("drift"),
        Vec::new()
    );

    // The next commits move the filled counters and are held to them.
    let ceiling = Ceiling {
        user_root: account,
        quotas: Quotas::default().with(Quota::Memories, 2),
    };
    // Stored at the rig's event time, as a served write's row is at its
    // event's, so its day's write and its row fall in one month.
    let more = MemoryRecord {
        claim_key: "claim-5".to_owned(),
        ..held_memory(
            t,
            account,
            Uuid::from_u128(0x4425),
            "ada",
            ada_key,
            "one too many",
        )
    };
    assert_eq!(
        rig.commit_charged(
            &store,
            event_types::SUBMISSION_REMEMBER,
            json!({ "artifact_id": more.memory_id.to_string() }),
            MetadataFold::MemoryHeld {
                imported: None,
                memory: more.clone(),
                enqueue: true,
                findings: Box::default(),
            },
            None,
            Some(ceiling),
        )
        .await,
        Err(StoreError::QuotaReached(QuotaReached {
            quota: Quota::Memories,
            limit: 2,
            used: 2,
        })),
        "the stored rows already reach the limit"
    );
    reject(&mut rig, &store, kept.memory_id)
        .await
        .expect("reject");
    rig.commit_charged(
        &store,
        event_types::SUBMISSION_REMEMBER,
        json!({ "artifact_id": more.memory_id.to_string() }),
        MetadataFold::MemoryHeld {
            imported: None,
            memory: more.clone(),
            enqueue: true,
            findings: Box::default(),
        },
        None,
        Some(ceiling),
    )
    .await
    .expect("the rejection freed a memory");
    assert_eq!(
        store
            .user_usage(t, account, &now)
            .await
            .expect("usage")
            .memories,
        2
    );
    for month in [Month::of(&now), Month::of(&more.created_at)] {
        assert_eq!(
            store.usage_drift(t, month).await.expect("drift"),
            Vec::new()
        );
    }
    drop_dbs(&created).await;
}

/// An account of `rig`'s tenant under a `universe`: its root's id.
async fn metered_account(rig: &mut ChainRig, store: &PgStore, seed: u128) -> Uuid {
    let t = rig.tenant_id;
    let universe = workspace_record(t, Uuid::from_u128(seed), None, "universe");
    let root = oml_app::types::WorkspaceRecord {
        user_root: true,
        ..workspace_record(
            t,
            Uuid::from_u128(seed + 1),
            Some(universe.workspace_id),
            "ada",
        )
    };
    let account = root.workspace_id;
    for w in [universe, root] {
        rig.create_workspace(store, w).await;
    }
    account
}

/// The indexes on `table`'s chain columns that are attached to
/// `memories_chain_first`, by partition.
async fn chain_indexes(conn: &mut PgConnection) -> Vec<(String, String, bool)> {
    sqlx::query_as(
        "SELECT x.indrelid::regclass::text, pg_get_indexdef(x.indexrelid), x.indisvalid \
           FROM pg_inherits i JOIN pg_index x ON x.indexrelid = i.inhrelid \
          WHERE i.inhparent = to_regclass('memories_chain_first') \
          ORDER BY 1",
    )
    .fetch_all(conn)
    .await
    .expect("the chain index's partitions")
}

/// 0045 gives every tenant's partition the index a chain's first version is
/// read by, attached to the parent's and valid, and a tenant created after
/// it inherits one: the fold's account lookup is an index probe on the
/// chain in every partition, never a scan of its workspace (ADR-0071 d2,
/// d3).
#[tokio::test]
async fn migration_0045_gives_every_tenants_partition_the_chain_index_and_a_later_tenant_inherits_it()
 {
    if !splits().await {
        return;
    }
    let created = Mutex::new(Vec::new());
    let (db, conn) = schema_through(&created, 43).await;
    drop(conn);
    let store = PgStore::connect(&serving_url(&db))
        .await
        .expect("connect")
        .with_owner_url(&owner_url(&db));
    let mut before = ChainRig::new(450).before_approval();
    before.seed_chain(&store, 0).await;
    store
        .migrate(&owner_url(&db))
        .await
        .expect("0045 applies over a database at 0043");
    let mut after = ChainRig::new(451);
    after.seed_chain(&store, 0).await;

    let mut owner = owner_conn(&store).await;
    let indexes = chain_indexes(&mut owner).await;
    assert_eq!(
        indexes.len(),
        2,
        "one for each tenant's partition: {indexes:?}"
    );
    for (partition, definition, valid) in &indexes {
        assert!(
            definition
                .ends_with("(tenant_id, workspace_id, claim_key, created_at) WHERE (version = 1)"),
            "{partition}: {definition}"
        );
        assert!(valid, "{partition}");
    }
    let parent_valid: bool = sqlx::query_scalar(
        "SELECT indisvalid FROM pg_index WHERE indexrelid = to_regclass('memories_chain_first')",
    )
    .fetch_one(&mut owner)
    .await
    .expect("the parent's index");
    assert!(parent_valid, "every partition's index is attached");
    // The account lookup names no status, so the live-states index cannot
    // answer it, and it reads a chain's versions 1 in the index's order.
    let lookup: String =
        sqlx::query_scalar("SELECT prosrc FROM pg_proc WHERE proname = 'oml_chain_account'")
            .fetch_one(&mut owner)
            .await
            .expect("the function");
    assert!(
        lookup.contains("AND m.version = 1") && lookup.contains("ORDER BY m.created_at"),
        "{lookup}"
    );
    drop(owner);
    drop_dbs(&created).await;
}

/// A tenant key's first version of a claim charges no account and starts a
/// chain that is no account's, so its commit runs no metering statement:
/// it commits with the meters' tables locked by another session and the
/// functions the meters read renamed away (ADR-0071 d1, d3; #100).
#[tokio::test]
async fn a_tenant_keys_first_version_commits_without_touching_the_meters() {
    if !splits().await {
        return;
    }
    let created = Mutex::new(Vec::new());
    let store = fresh_store(&created).await;
    let mut rig = ChainRig::new(452);
    rig.seed_chain(&store, 0).await;
    let t = rig.tenant_id;
    let crew = workspace_record(t, Uuid::from_u128(0x4520), None, "universe");
    rig.create_workspace(&store, crew.clone()).await;
    let tenant_key = Uuid::from_u128(0x4521);
    rig.issue_key(&store, key_record(t, tenant_key, Role::Contributor, None))
        .await;
    let held = |n: u128| {
        held_memory(
            t,
            crew.workspace_id,
            Uuid::from_u128(0x4530 + n),
            "crew",
            tenant_key,
            "a crew's fact",
        )
    };
    let write = |memory: MemoryRecord| {
        let payload = json!({ "artifact_id": memory.memory_id.to_string() });
        let fold = MetadataFold::MemoryHeld {
            imported: None,
            memory,
            enqueue: true,
            findings: Box::default(),
        };
        (payload, fold)
    };
    // A first commit, so the store has found the meters.
    let (payload, fold) = write(held(1));
    rig.commit(
        &store,
        event_types::SUBMISSION_REMEMBER,
        payload,
        fold,
        None,
    )
    .await
    .expect("a tenant key's write");

    let mut owner = owner_conn(&store).await;
    for function in ["oml_chain_live", "oml_chain_account"] {
        owner
            .execute(
                format!("ALTER FUNCTION {function}(uuid, uuid, text) RENAME TO away_{function}")
                    .as_str(),
            )
            .await
            .expect("rename");
    }
    let mut locker = owner_conn(&store).await;
    locker.execute("BEGIN").await.expect("begin");
    locker
        .execute("LOCK TABLE account_meters, account_activity IN ACCESS EXCLUSIVE MODE")
        .await
        .expect("lock the meters");
    // As a served write commits: the request says what the use case read,
    // an author of no account and a claim_key no row carries yet.
    let (payload, fold) = write(held(2));
    let event = rig.next_event(event_types::SUBMISSION_REMEMBER, payload);
    let committed = tokio::time::timeout(
        std::time::Duration::from_secs(10),
        store.commit(CommitRequest {
            outbox: OutboxRow {
                event_id: event.envelope.event_id,
                topic: event.envelope.event_type.clone(),
                payload: json!({ "seq": event.envelope.seq }),
            },
            event,
            fold,
            idempotency: None,
            ceiling: None,
            written: Some(oml_app::ports::Written {
                author_account: None,
                starts_chain: true,
            }),
        }),
    )
    .await;
    locker.execute("ROLLBACK").await.expect("unlock");
    for function in ["oml_chain_live", "oml_chain_account"] {
        owner
            .execute(
                format!("ALTER FUNCTION away_{function}(uuid, uuid, text) RENAME TO {function}")
                    .as_str(),
            )
            .await
            .expect("rename back");
    }
    committed
        .expect("the commit does not wait on the meters' tables")
        .expect("the commit calls neither function");
    assert_eq!(
        store
            .usage_accounts(t, oml_app::domain::usage::Month::of(&held(1).created_at))
            .await
            .expect("accounts"),
        Vec::new(),
        "a tenant key's rows make no account"
    );
    drop(owner);
    drop(locker);
    drop_dbs(&created).await;
}

/// A counter never goes below zero: the table refuses a negative count,
/// and a fold that takes one off a counter already at zero, which only a
/// drifted counter is, leaves it at zero and commits, so a rejection or a
/// revocation is never refused for its account's bookkeeping; the drift
/// report still names the counter (ADR-0071 d3, d8).
#[tokio::test]
async fn a_counter_never_goes_below_zero_and_a_fold_on_a_drifted_one_still_commits() {
    use oml_app::domain::usage::{Meter, Month};
    if !splits().await {
        return;
    }
    let created = Mutex::new(Vec::new());
    let store = fresh_store(&created).await;
    let mut rig = ChainRig::new(453);
    rig.seed_chain(&store, 0).await;
    let t = rig.tenant_id;
    let account = metered_account(&mut rig, &store, 0x4540).await;
    let key_id = Uuid::from_u128(0x4550);
    rig.issue_key(
        &store,
        KeyRecord {
            user: Some(account),
            ..key_record(t, key_id, Role::Contributor, None)
        },
    )
    .await;
    let memory = held_memory(t, account, Uuid::from_u128(0x4560), "ada", key_id, "a fact");
    rig.commit(
        &store,
        event_types::SUBMISSION_REMEMBER,
        json!({ "artifact_id": memory.memory_id.to_string() }),
        MetadataFold::MemoryHeld {
            imported: None,
            memory: memory.clone(),
            enqueue: true,
            findings: Box::default(),
        },
        None,
    )
    .await
    .expect("held");

    let mut owner = owner_conn(&store).await;
    sqlx::query("SELECT set_config('oml.tenant_id', $1, false)")
        .bind(t.to_string())
        .execute(&mut owner)
        .await
        .expect("tenant");
    let negative = sqlx::query("UPDATE account_meters SET memories = -1 WHERE user_root = $1")
        .bind(account)
        .execute(&mut owner)
        .await;
    assert_eq!(
        refused_code(negative, "a negative count"),
        "23514",
        "the table's check refuses it"
    );
    // The counters drift to zero by hand, then the folds take one off each.
    sqlx::query("UPDATE account_meters SET memories = 0, keys = 0 WHERE user_root = $1")
        .bind(account)
        .execute(&mut owner)
        .await
        .expect("a drifted counter");
    reject(&mut rig, &store, memory.memory_id)
        .await
        .expect("the rejection commits");
    rig.revoke_key(&store, key_id)
        .await
        .expect("the revocation commits");
    let usage = store
        .user_usage(t, account, &memory.created_at)
        .await
        .expect("usage");
    assert_eq!((usage.memories, usage.keys), (0, 0));
    let stored: (i64, i64) =
        sqlx::query_as("SELECT memories, keys FROM account_meters WHERE user_root = $1")
            .bind(account)
            .fetch_one(&mut owner)
            .await
            .expect("the row");
    assert_eq!(stored, (0, 0), "never below zero");
    assert_eq!(
        store
            .usage_drift(t, Month::of(&memory.created_at))
            .await
            .expect("drift")
            .iter()
            .map(|d| d.meter)
            .collect::<Vec<_>>(),
        Vec::<Meter>::new(),
        "the rows hold none of either now, as the counters say"
    );
    drop(owner);
    drop_dbs(&created).await;
}

/// Writers that make no check before they commit race at the ceiling
/// itself: each extends whatever head it reads and commits, again after a
/// conflict, until it is in or refused. Of eight at three free memories
/// exactly three commit, and the commit's own ceiling refuses the other
/// five, each naming the limit and the count it found reached; the
/// counters are the rows (ADR-0071 d3).
#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
async fn writers_that_skip_the_pre_check_are_held_by_the_commits_own_ceiling() {
    use oml_app::domain::signup::{Quota, QuotaReached, Quotas};
    use oml_app::domain::usage::Month;
    use oml_app::ports::Ceiling;
    if !splits().await {
        return;
    }
    let created = Mutex::new(Vec::new());
    let store = fresh_store(&created).await;
    let mut rig = ChainRig::new(454);
    rig.seed_chain(&store, 0).await;
    let t = rig.tenant_id;
    let account = metered_account(&mut rig, &store, 0x4570).await;
    let key_id = Uuid::from_u128(0x4580);
    rig.issue_key(
        &store,
        KeyRecord {
            user: Some(account),
            ..key_record(t, key_id, Role::Contributor, None)
        },
    )
    .await;
    let ceiling = Ceiling {
        user_root: account,
        quotas: Quotas::default().with(Quota::Memories, 3),
    };
    let writers: Vec<_> = (1..=8_u64)
        .map(|lane| {
            let (store, mut lane_rig) = (store.clone(), rig.lane(lane));
            tokio::spawn(async move {
                let memory = held_memory(
                    t,
                    account,
                    Uuid::from_u128(0x4590 + u128::from(lane)),
                    "ada",
                    key_id,
                    "a fact",
                );
                loop {
                    lane_rig.follow(&store).await;
                    match lane_rig
                        .commit_charged(
                            &store,
                            event_types::SUBMISSION_REMEMBER,
                            json!({ "artifact_id": memory.memory_id.to_string() }),
                            MetadataFold::MemoryHeld {
                                imported: None,
                                memory: memory.clone(),
                                enqueue: true,
                                findings: Box::default(),
                            },
                            None,
                            Some(ceiling),
                        )
                        .await
                    {
                        Ok(_) => return None,
                        Err(
                            StoreError::SeqConflict { .. } | StoreError::PrevHashConflict { .. },
                        ) => {}
                        Err(StoreError::QuotaReached(reached)) => return Some(reached),
                        Err(other) => {
                            panic!("a writer fails only at the head or the ceiling: {other}")
                        }
                    }
                }
            })
        })
        .collect();
    let mut refused = Vec::new();
    for writer in writers {
        refused.extend(writer.await.expect("a writer"));
    }
    assert_eq!(
        refused,
        vec![
            QuotaReached {
                quota: Quota::Memories,
                limit: 3,
                used: 3,
            };
            5
        ],
        "five are refused by the ceiling, at the count that reached it"
    );
    let at = held_memory(t, account, Uuid::nil(), "ada", key_id, "").created_at;
    let usage = store.user_usage(t, account, &at).await.expect("usage");
    assert_eq!((usage.memories, usage.writes), (3, 3));
    assert_eq!(
        store.usage_drift(t, Month::of(&at)).await.expect("drift"),
        Vec::new()
    );
    drop_dbs(&created).await;
}

// ---------------------------------------------------------------------------
// The claim kinds and the withdrawn state (migrations 0048, 0049; ADR-0080
// d1; ADR-0081 d1; ADR-0086 d1; ADR-0083 d13)
// ---------------------------------------------------------------------------

/// A writer key used by an agent, with writer and reader on `node`.
async fn writer_pg(app: &PgApp, admin: &str, node: Uuid) -> String {
    app.issue_key(
        admin,
        &oml_app::types::IssueKeyRequest {
            profile: None,
            role: Role::Contributor,
            name: name("kinds-writer"),
            principal: "kinds/agent".to_owned(),
            used_by: Some(oml_app::domain::UsedBy::Agent),
            default_workspace: Some(node.into()),
            crew: None,
            grants: [Role::Submitter, Role::Reader]
                .into_iter()
                .map(|role| oml_app::types::GrantRequest {
                    node: node.into(),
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
    .expect("a writer key")
    .value
}

fn kind_submit(
    idem: &str,
    kind: oml_app::domain::MemoryKind,
    body: &str,
    claim_key: Option<&str>,
    kind_fields: Option<oml_app::types::KindFields>,
) -> oml_app::types::SubmitRequest {
    oml_app::types::SubmitRequest {
        on_similar: Default::default(),
        idempotency_key: idem.to_owned(),
        claim_key: claim_key.map(str::to_owned),
        verb: None,
        kind,
        body: body.to_owned(),
        workspace: None,
        derives_from: Vec::new(),
        severity: None,
        rule: None,
        kind_fields,
        valid_from: None,
        valid_until: None,
        anchor: None,
        format: None,
        title: None,
        origin: None,
    }
}

#[tokio::test]
async fn a_skill_a_document_and_a_test_case_round_trip_their_fields_through_postgres() {
    if !splits().await {
        return;
    }
    let created = Mutex::new(Vec::new());
    let store = fresh_store(&created).await;
    let app = app_over_pg(&store);
    let boot = bootstrap_pg(&app, "kinds").await;
    let admin = boot.admin_key.value.as_str();
    let crew = workspace_pg(&app, admin, "crew", boot.root_workspace_id).await;
    let writer = writer_pg(&app, admin, crew).await;
    let skill = oml_app::types::KindFields::Skill {
        name: "deploy".to_owned(),
        description: "Deploy the service.".to_owned(),
    };
    let test = oml_app::types::KindFields::Test {
        shape: oml_app::domain::claim_kinds::TestShape::Recall,
    };
    let cases = [
        (
            kind_submit(
                "k-skill",
                MemoryKind::Skill,
                "Run the deploy script.",
                None,
                Some(skill.clone()),
            ),
            "skill/deploy",
            skill,
        ),
        (
            kind_submit(
                "k-doc",
                MemoryKind::Document,
                "# Runbook\nStep one.",
                None,
                None,
            ),
            "doc/runbook",
            oml_app::types::KindFields::Document {
                title: Some("Runbook".to_owned()),
            },
        ),
        (
            kind_submit(
                "k-test",
                MemoryKind::Test,
                r#"{"query":"runbook","expected":["doc/runbook"],"within":3}"#,
                Some("test/finds-the-runbook"),
                Some(test.clone()),
            ),
            "test/finds-the-runbook",
            test,
        ),
    ];
    for (req, key, fields) in &cases {
        let receipt = app
            .submit_memory(writer.as_str(), req)
            .await
            .expect("a held version of the kind")
            .receipt;
        assert_eq!(receipt.claim_key, *key);
        let row = store
            .memory(boot.tenant_id, receipt.memory_id)
            .await
            .expect("read")
            .expect("row");
        assert_eq!(row.kind, req.kind);
        assert_eq!(row.kind_fields.as_deref(), Some(fields));
    }
    drop_dbs(&created).await;
}

#[tokio::test]
async fn a_withdrawn_version_leaves_the_live_claim_index() {
    if !splits().await {
        return;
    }
    let created = Mutex::new(Vec::new());
    let store = fresh_store(&created).await;
    let db: String = sqlx::query_scalar("SELECT current_database()::text")
        .fetch_one(store.pool())
        .await
        .expect("database name");
    let app = app_over_pg(&store);
    let boot = bootstrap_pg(&app, "withdrawn").await;
    let admin = boot.admin_key.value.as_str();
    let crew = workspace_pg(&app, admin, "crew", boot.root_workspace_id).await;
    let writer = writer_pg(&app, admin, crew).await;
    let req = |idem: &str| {
        kind_submit(
            idem,
            oml_app::domain::MemoryKind::Memory,
            &format!("The quote holds for 30 days ({idem})."),
            Some("quote-validity"),
            None,
        )
    };
    let first = app
        .submit_memory(writer.as_str(), &req("w-1"))
        .await
        .expect("a held version")
        .receipt;
    // While held, the key is live: a second version 1 is refused.
    let err = app
        .submit_memory(writer.as_str(), &req("w-2"))
        .await
        .unwrap_err();
    assert!(
        matches!(err, oml_app::types::AppError::ClaimKeyConflict),
        "{err:?}"
    );
    // Withdrawn, as #401's act leaves it (no verb writes the state yet).
    let mut owner = admin_in(&db).await;
    let done =
        sqlx::query("UPDATE memories SET status = 'withdrawn' WHERE tenant_id = $1 AND id = $2")
            .bind(boot.tenant_id)
            .bind(first.memory_id)
            .execute(&mut owner)
            .await
            .expect("the check admits withdrawn");
    assert_eq!(done.rows_affected(), 1);
    owner.close().await.expect("close");
    let row = store
        .memory(boot.tenant_id, first.memory_id)
        .await
        .expect("read")
        .expect("row");
    assert_eq!(row.status, MemoryStatus::Withdrawn);
    // The key is released, as a rejected version releases it.
    app.submit_memory(writer.as_str(), &req("w-3"))
        .await
        .expect("a fresh claim under the released key");
    drop_dbs(&created).await;
}

#[tokio::test]
async fn the_kind_field_check_refuses_a_skill_name_on_another_kind() {
    if !splits().await {
        return;
    }
    let created = Mutex::new(Vec::new());
    let store = fresh_store(&created).await;
    let db: String = sqlx::query_scalar("SELECT current_database()::text")
        .fetch_one(store.pool())
        .await
        .expect("database name");
    let app = app_over_pg(&store);
    let boot = bootstrap_pg(&app, "kindcheck").await;
    let admin = boot.admin_key.value.as_str();
    let crew = workspace_pg(&app, admin, "crew", boot.root_workspace_id).await;
    let writer = writer_pg(&app, admin, crew).await;
    let memory = app
        .submit_memory(
            writer.as_str(),
            &kind_submit(
                "c-1",
                oml_app::domain::MemoryKind::Memory,
                "A plain memory.",
                None,
                None,
            ),
        )
        .await
        .expect("a memory")
        .receipt;
    let mut owner = admin_in(&db).await;
    let refused = sqlx::query(
        "UPDATE memories SET skill_name = 'deploy', skill_description = 'x' \
         WHERE tenant_id = $1 AND id = $2",
    )
    .bind(boot.tenant_id)
    .bind(memory.memory_id)
    .execute(&mut owner)
    .await
    .expect_err("memories_kind_fields refuses a skill's fields on a memory");
    assert!(
        refused.to_string().contains("memories_kind_fields"),
        "{refused}"
    );
    owner.close().await.expect("close");
    drop_dbs(&created).await;
}

#[tokio::test]
async fn migration_0052_releases_a_lane_claim_a_crew_key_took_before_the_lane() {
    if !splits().await {
        return;
    }
    let created = Mutex::new(Vec::new());
    let store = fresh_store(&created).await;
    let db: String = sqlx::query_scalar("SELECT current_database()::text")
        .fetch_one(store.pool())
        .await
        .expect("database name");
    let app = app_over_pg(&store);
    let boot = bootstrap_pg(&app, "stranded").await;
    let admin = boot.admin_key.value.as_str();
    let crew = workspace_pg(&app, admin, "crew", boot.root_workspace_id).await;
    let writer = writer_pg(&app, admin, crew).await;
    let crew_key = reviewer_pg(&app, admin, "crew-reviewer", "crew/reviewer", crew).await;
    let person_key = app
        .issue_key(
            admin,
            &oml_app::types::IssueKeyRequest {
                profile: None,
                role: Role::Reviewer,
                name: name("person-reviewer"),
                principal: "a-person".to_owned(),
                used_by: Some(oml_app::domain::UsedBy::Person),
                default_workspace: None,
                crew: None,
                connect_code: false,
                user: None,
                guardrail_scope: None,
                grants: vec![oml_app::types::GrantRequest {
                    node: crew.into(),
                    role: Role::Reviewer,
                    deny: Vec::new(),
                    covers: oml_app::domain::access::Covers::Subtree,
                    create: false,
                }],
                expiry: None,
                requests_per_minute: None,
                person: None,
                create_workspaces: Vec::new(),
                binding: None,
            },
        )
        .await
        .expect("a person's reviewer key");
    let mut ids = Vec::new();
    for n in 0..3 {
        ids.push(
            app.submit_memory(
                writer.as_str(),
                &kind_submit(
                    &format!("s-{n}"),
                    MemoryKind::Steering,
                    &format!("Quote rule {n} in USD/t."),
                    None,
                    None,
                ),
            )
            .await
            .expect("steering")
            .receipt
            .memory_id,
        );
    }
    // Three claims taken before the lane, as the store kept them: one by a
    // crew key, one by a person's reviewer key, one by a key with no row.
    let ghost = Uuid::from_u128(0x6057);
    for (principal, key) in [
        ("crew/reviewer", crew_key.key_id),
        ("a-person", person_key.key_id),
        ("ghost", ghost),
    ] {
        store
            .review_claim_next(
                boot.tenant_id,
                principal,
                key,
                &[crew],
                oml_app::types::ReviewLane::Any,
            )
            .await
            .expect("claim")
            .expect("a steering row");
    }
    let holders = |db: String| async move {
        let mut owner = admin_in(&db).await;
        let rows: Vec<(Uuid, Option<Uuid>)> = sqlx::query_as(
            "SELECT memory_id, held_by_key FROM review_queue ORDER BY held_since, memory_id",
        )
        .fetch_all(&mut owner)
        .await
        .expect("the queue");
        owner.close().await.expect("close");
        rows
    };
    let before = holders(db.clone()).await;
    assert_eq!(
        before.iter().filter(|(_, h)| h.is_some()).count(),
        3,
        "{before:?}"
    );
    let run = |db: String| async move {
        let mut owner = admin_in(&db).await;
        owner
            .execute(include_str!(
                "../../../../migrations/0052_release_stranded_lane_claims.sql"
            ))
            .await
            .expect("0052 runs");
        owner.close().await.expect("close");
    };
    run(db.clone()).await;
    let after = holders(db.clone()).await;
    // The person's claim stands; the crew's and the ghost's are released.
    let held: Vec<Option<Uuid>> = after.iter().map(|(_, h)| *h).collect();
    assert_eq!(
        held.iter()
            .filter(|h| **h == Some(person_key.key_id))
            .count(),
        1,
        "{after:?}"
    );
    assert_eq!(held.iter().filter(|h| h.is_none()).count(), 2, "{after:?}");
    // A second run changes nothing.
    run(db.clone()).await;
    assert_eq!(holders(db.clone()).await, after);
    // The released rows return to the lane for a person.
    let served = store
        .review_claim_next(
            boot.tenant_id,
            "another-person",
            Uuid::from_u128(0xFEED),
            &[crew],
            oml_app::types::ReviewLane::Person,
        )
        .await
        .expect("claim")
        .expect("released to the lane");
    assert!(ids.contains(&served.memory_id));
    drop_dbs(&created).await;
}

// ---------------------------------------------------------------------------
// Demotion and erasure, the fix acts' primitives (ADR-0089 d16; ADR-0005 d2,
// amended 2026-11-17; #454, #455)
// ---------------------------------------------------------------------------

/// A claim of two promoted versions over the serving role: (app, tenant,
/// admin key value, writer key value, v1, v2 the tip).
async fn two_promoted_pg(
    store: &PgStore,
    tenant: &str,
) -> (PgApp, Uuid, String, String, Uuid, Uuid) {
    two_promoted_pg_with(store, tenant, false).await
}

/// [`two_promoted_pg`] with its admin key linked to `alice`, as the fix act
/// that demotes and erases requires (#502).
async fn fix_two_promoted_pg(
    store: &PgStore,
    tenant: &str,
) -> (PgApp, Uuid, String, String, Uuid, Uuid) {
    two_promoted_pg_with(store, tenant, true).await
}

async fn two_promoted_pg_with(
    store: &PgStore,
    tenant: &str,
    person: bool,
) -> (PgApp, Uuid, String, String, Uuid, Uuid) {
    let app = app_over_pg(store);
    let boot = if person {
        person_bootstrap_pg(&app, tenant).await
    } else {
        bootstrap_pg(&app, tenant).await
    };
    let admin = boot.admin_key.value.clone();
    let crew = workspace_pg(&app, &admin, "crew", boot.root_workspace_id).await;
    let writer = writer_pg(&app, &admin, crew).await;
    let reviewer = reviewer_pg(&app, &admin, "fix-reviewer", "fix/reviewer", crew).await;
    let v1 = app
        .submit_memory(
            writer.as_str(),
            &kind_submit(
                "fx-1",
                MemoryKind::Memory,
                "The canary drains first.",
                Some("canary"),
                None,
            ),
        )
        .await
        .expect("submit")
        .receipt
        .memory_id;
    app.post_verdict(&reviewer.value, v1, oml_app::types::Verdict::Approve, None)
        .await
        .expect("promote v1");
    let v2 = app
        .supersede(
            writer.as_str(),
            &oml_app::types::SupersedeRequest {
                on_similar: Default::default(),
                anchor: None,
                origin: None,
                expected_version: 1,
                idempotency_key: "fx-2".to_owned(),
                target_id: v1,
                body: "The canary drains and settles first.".to_owned(),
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
                format: None,
                title: None,
            },
        )
        .await
        .expect("supersede")
        .receipt
        .memory_id;
    app.post_verdict(&reviewer.value, v2, oml_app::types::Verdict::Approve, None)
        .await
        .expect("ratify v2");
    (app, boot.tenant_id, admin, writer, v1, v2)
}

/// One row of `sql` over `tenant`'s rows, as the owner, binding `id`.
async fn owner_row(store: &PgStore, tenant: Uuid, sql: &str, id: Uuid) -> sqlx::postgres::PgRow {
    let mut owner = owner_conn(store).await;
    let mut tx = owner.begin().await.expect("begin");
    sqlx::query("SELECT set_config('oml.tenant_id', $1, true)")
        .bind(tenant.to_string())
        .execute(&mut *tx)
        .await
        .expect("tenant");
    let row = sqlx::query(sql)
        .bind(tenant)
        .bind(id)
        .fetch_one(&mut *tx)
        .await
        .expect("owner read");
    tx.rollback().await.expect("rollback");
    row
}

#[tokio::test]
async fn a_demotion_returns_the_tip_and_keeps_the_text_in_postgres() {
    if !splits().await {
        return;
    }
    let created = Mutex::new(Vec::new());
    let store = fresh_store(&created).await;
    let (app, tenant, admin, _writer, v1, v2) = fix_two_promoted_pg(&store, "demote").await;
    let demotion = fix_pg(&app, admin.as_str(), oml_app::types::FixAct::Demote, v2)
        .await
        .expect("demote the tip");
    assert_eq!(demotion.served_id, Some(v1));
    let row = store.memory(tenant, v2).await.expect("read").expect("row");
    assert_eq!(row.status, MemoryStatus::Demoted);
    assert!(!row.is_tip);
    assert_eq!(row.body, "The canary drains and settles first.", "R4");
    let tip = store
        .claim_tip(tenant, row.workspace_id, "canary")
        .await
        .expect("tip")
        .expect("a tip");
    assert_eq!(tip.memory_id, v1);
    // The demoted version's postings are off, kept (ADR-0052 d7).
    let state = owner_row(
        &store,
        tenant,
        "SELECT count(*) FILTER (WHERE state = 2), count(*) FROM search_postings \
          WHERE tenant_id = $1 AND memory_id = $2",
        v2,
    )
    .await;
    let (off, all): (i64, i64) = (state.get(0), state.get(1));
    assert!(all > 0 && off == all, "{off} of {all} postings off");
    // Demoting it again is refused before the store; its claim's version
    // below, once demoted, returns no tip.
    assert!(matches!(
        fix_pg(&app, admin.as_str(), oml_app::types::FixAct::Demote, v2)
            .await
            .unwrap_err(),
        AppError::FixTargetNotPromoted { .. }
    ));
    let last = fix_pg(&app, admin.as_str(), oml_app::types::FixAct::Demote, v1)
        .await
        .expect("demote v1");
    assert_eq!(last.served_id, None);
    assert!(
        store
            .claim_tip(tenant, row.workspace_id, "canary")
            .await
            .expect("tip")
            .is_none()
    );
    drop_dbs(&created).await;
}

#[tokio::test]
async fn an_erase_leaves_no_clear_body_in_the_live_row_its_passages_queue_telemetry_or_vocabulary()
{
    if !splits().await {
        return;
    }
    let created = Mutex::new(Vec::new());
    let store = fresh_store(&created).await;
    let (app, tenant, admin, writer, v1, v2) = fix_two_promoted_pg(&store, "erase").await;
    // A held successor in the review queue, a passage of v2, and a recall
    // that served v2 with its query text kept (the tenant opted in).
    let v3 = app
        .supersede(
            writer.as_str(),
            &oml_app::types::SupersedeRequest {
                on_similar: Default::default(),
                anchor: None,
                origin: None,
                expected_version: 2,
                idempotency_key: "fx-3".to_owned(),
                target_id: v2,
                body: "The canary drains, settles and waits first.".to_owned(),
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
                format: None,
                title: None,
            },
        )
        .await
        .expect("supersede")
        .receipt
        .memory_id;
    owner_exec(
        &store,
        tenant,
        "INSERT INTO document_passages (tenant_id, memory_id, ordinal, start_line, end_line, \
                fragment, body_bytes, search_text) \
         VALUES ($1, $2, 0, 1, 1, 'L1-L1', 36, 'The canary drains and settles first.')",
        v2,
    )
    .await;
    owner_exec(
        &store,
        tenant,
        "UPDATE tenants SET telemetry_query_text_since = now() - interval '1 day' \
          WHERE id = $1 AND $2::uuid IS NOT NULL",
        v2,
    )
    .await;
    owner_exec(
        &store,
        tenant,
        "INSERT INTO recall_events (tenant_id, recall_id, created_at, key_id, principal, \
                scope_workspace_id, pipeline, access, query_digest, query_text, hit_ids, hit_scores) \
         SELECT $1, gen_random_uuid(), now(), k.id, 'rhea', m.workspace_id, 'bm25-postings', \
                'postings', decode(repeat('ab', 32), 'hex'), 'canary settles', ARRAY[$2::uuid], \
                ARRAY[1.0::real] \
           FROM memories m, LATERAL (SELECT id FROM api_keys WHERE tenant_id = $1 LIMIT 1) k \
          WHERE m.tenant_id = $1 AND m.id = $2",
        v2,
    )
    .await;
    let vocabulary = "SELECT count(*) FROM search_vocabulary \
                       WHERE tenant_id = $1 AND $2::uuid IS NOT NULL \
                         AND (word LIKE 'canar%' OR word LIKE 'settl%')";
    let traces = |sql: &'static str, id: Uuid| {
        let store = &store;
        async move { owner_row(store, tenant, sql, id).await.get::<i64, _>(0) }
    };
    let passages = "SELECT count(*) FROM document_passages WHERE tenant_id = $1 AND memory_id = $2";
    let queued = "SELECT count(*) FROM review_queue WHERE tenant_id = $1 AND memory_id = $2";
    let texts = "SELECT count(*) FROM recall_events \
                  WHERE tenant_id = $1 AND $2 = ANY(hit_ids) AND query_text IS NOT NULL";
    assert_eq!(
        traces(passages, v2).await,
        1,
        "control: the passage is there"
    );
    assert_eq!(traces(queued, v3).await, 1, "control: v3 is queued");
    assert_eq!(
        traces(texts, v2).await,
        1,
        "control: the query text is kept"
    );
    assert!(
        traces(vocabulary, v2).await > 0,
        "control: the words are offered"
    );
    let before = owner_row(
        &store,
        tenant,
        "SELECT claim_digest, body_bytes FROM memories WHERE tenant_id = $1 AND id = $2",
        v1,
    )
    .await;
    let (digest, bytes): (Vec<u8>, i32) = (before.get(0), before.get(1));
    fix_pg(&app, admin.as_str(), oml_app::types::FixAct::Erase, v2)
        .await
        .expect("erase");
    let erased = store
        .events_range(tenant, 1, 10_000)
        .await
        .expect("the journal");
    let erase = erased
        .iter()
        .rev()
        .find(|e| e.envelope.event_type == oml_app::domain::event_types::LIFECYCLE_ERASE)
        .expect("the erase");
    assert_eq!(
        erase.envelope.payload["artifact_ids"]
            .as_array()
            .map(Vec::len),
        Some(3),
        "every version of the claim"
    );
    assert_eq!(traces(passages, v2).await, 0, "no passage");
    assert_eq!(traces(queued, v3).await, 0, "off the review queue");
    let erased_events = "SELECT count(*) FROM recall_events \
                          WHERE tenant_id = $1 AND $2 = ANY(hit_ids)";
    assert_eq!(traces(erased_events, v2).await, 0, "no event names v2");
    assert_eq!(
        traces(
            "SELECT count(*) FROM recall_events \
              WHERE tenant_id = $1 AND $2::uuid IS NOT NULL AND query_text IS NOT NULL",
            v2
        )
        .await,
        0,
        "no query text is kept"
    );
    assert_eq!(traces(vocabulary, v2).await, 0, "no erased word is offered");
    for id in [v1, v2, v3] {
        let row = owner_row(
            &store,
            tenant,
            "SELECT status, is_tip, claim, rule IS NULL, search_text IS NULL, \
                    length(search_vector), cardinality(terms), \
                    (SELECT count(*) FROM search_postings p \
                      WHERE p.tenant_id = m.tenant_id AND p.memory_id = m.id), \
                    (SELECT count(*) FROM similar_keys s \
                      WHERE s.tenant_id = m.tenant_id AND s.memory_id = m.id) \
               FROM memories m WHERE tenant_id = $1 AND id = $2",
            id,
        )
        .await;
        assert_eq!(row.get::<String, _>(0), "erased");
        assert!(!row.get::<bool, _>(1));
        assert_eq!(row.get::<String, _>(2), "", "no clear body");
        assert!(row.get::<bool, _>(3));
        assert!(row.get::<bool, _>(4));
        assert_eq!(row.get::<i32, _>(5), 0, "no lexemes");
        assert_eq!(row.get::<i32, _>(6), 0);
        assert_eq!(row.get::<i64, _>(7), 0, "no postings");
        assert_eq!(row.get::<i64, _>(8), 0, "no similarity keys");
    }
    let after = owner_row(
        &store,
        tenant,
        "SELECT claim_digest, body_bytes FROM memories WHERE tenant_id = $1 AND id = $2",
        v1,
    )
    .await;
    assert_eq!(after.get::<Vec<u8>, _>(0), digest, "the digest stays (d5)");
    assert_eq!(after.get::<i32, _>(1), bytes);
    // Its author reads absence with provenance; no surface serves text.
    let own = app.get_memory(writer.as_str(), v1).await.expect("own get");
    assert_eq!(own.memory.status, MemoryStatus::Erased);
    assert!(own.memory.body.is_empty());
    let head = app
        .verify_chain(admin.as_str())
        .await
        .expect("the chain verifies after an erase");
    assert!(head.seq > 0);
    drop_dbs(&created).await;
}

/// Runs `sql` as the owner over `tenant`'s rows, binding `tenant` and `id`.
async fn owner_exec(store: &PgStore, tenant: Uuid, sql: &str, id: Uuid) {
    let mut owner = owner_conn(store).await;
    let mut tx = owner.begin().await.expect("begin");
    sqlx::query("SELECT set_config('oml.tenant_id', $1, true)")
        .bind(tenant.to_string())
        .execute(&mut *tx)
        .await
        .expect("tenant");
    sqlx::query(sql)
        .bind(tenant)
        .bind(id)
        .execute(&mut *tx)
        .await
        .expect("owner write");
    tx.commit().await.expect("commit");
}

/// A live key for `artifact`, as the lake writer stores one.
async fn live_key(store: &PgStore, tenant: Uuid, artifact: Uuid) {
    owner_exec(
        store,
        tenant,
        "INSERT INTO artifact_keys (tenant_id, artifact_id, wrapped_dek, kek_id) \
         VALUES ($1, $2, '\\x0102'::bytea, 'kek-1')",
        artifact,
    )
    .await;
}

/// A destroyed key row for `artifact`, as an erase leaves one.
async fn destroyed_key(store: &PgStore, tenant: Uuid, artifact: Uuid) {
    owner_exec(
        store,
        tenant,
        "INSERT INTO artifact_keys (tenant_id, artifact_id, wrapped_dek, kek_id, destroyed_at) \
         VALUES ($1, $2, NULL, 'kek-1', now() - interval '1 hour')",
        artifact,
    )
    .await;
}

/// `(wrapped_dek IS NULL, destroyed_at as text, kek_id)` of `artifact`'s key row.
async fn key_state(
    store: &PgStore,
    tenant: Uuid,
    artifact: Uuid,
) -> (bool, Option<String>, String) {
    let row = owner_row(
        store,
        tenant,
        "SELECT wrapped_dek IS NULL, destroyed_at::text, kek_id FROM artifact_keys \
          WHERE tenant_id = $1 AND artifact_id = $2",
        artifact,
    )
    .await;
    (row.get(0), row.get(1), row.get(2))
}

/// `sql` run by the serving role over `tenant`'s rows, binding `tenant`
/// and `id`: the error it is refused with, or `None` when it ran.
async fn serving_refusal(store: &PgStore, tenant: Uuid, sql: &str, id: Uuid) -> Option<String> {
    let mut tx = store.pool().begin().await.expect("begin");
    sqlx::query("SELECT set_config('oml.tenant_id', $1, true)")
        .bind(tenant.to_string())
        .execute(&mut *tx)
        .await
        .expect("tenant");
    let out = sqlx::query(sql)
        .bind(tenant)
        .bind(id)
        .execute(&mut *tx)
        .await;
    match out {
        Ok(_) => {
            tx.commit().await.expect("commit");
            None
        }
        Err(e) => Some(e.to_string()),
    }
}

#[tokio::test]
async fn an_erase_destroys_the_versions_data_key_and_no_other() {
    if !splits().await {
        return;
    }
    let created = Mutex::new(Vec::new());
    let store = fresh_store(&created).await;
    let (app, tenant, admin, writer, v1, v2) = fix_two_promoted_pg(&store, "erasekey").await;
    // Another claim of the same tenant, and another tenant's version, each
    // keyed by the lake writer: the erase reaches neither.
    let untouched = app
        .submit_memory(
            writer.as_str(),
            &kind_submit(
                "fx-other",
                MemoryKind::Memory,
                "The blue pool drains last.",
                Some("blue-pool"),
                None,
            ),
        )
        .await
        .expect("submit")
        .receipt
        .memory_id;
    // A second tenant of the same store, through the same app; its key row
    // names a version id of its own.
    let other_tenant = bootstrap_pg(&app, "erasekey-other").await.tenant_id;
    let other_v1 = Uuid::from_u128(0xE7A5_E0001);
    // The lake writer keyed v1; v2 it has not reached.
    live_key(&store, tenant, v1).await;
    live_key(&store, tenant, untouched).await;
    live_key(&store, other_tenant, other_v1).await;
    fix_pg(&app, admin.as_str(), oml_app::types::FixAct::Erase, v1)
        .await
        .expect("erase");
    let (gone, destroyed, _) = key_state(&store, tenant, v1).await;
    assert!(gone, "the wrapped key is gone");
    assert!(destroyed.is_some(), "and its destruction stamped");
    let unkeyed = owner_row(
        &store,
        tenant,
        "SELECT count(*) FROM artifact_keys WHERE tenant_id = $1 AND artifact_id = $2",
        v2,
    )
    .await;
    assert_eq!(
        unkeyed.get::<i64, _>(0),
        0,
        "the lake writer writes the destroyed row it never keyed"
    );
    assert_eq!(
        key_state(&store, tenant, untouched).await,
        (false, None, "kek-1".to_owned()),
        "another claim's key stays live"
    );
    assert_eq!(
        key_state(&store, other_tenant, other_v1).await,
        (false, None, "kek-1".to_owned()),
        "another tenant's key stays live"
    );
    drop_dbs(&created).await;
}

/// The serving role destroys a key and reads nothing of it (migration 0056).
#[tokio::test]
async fn the_serving_role_cannot_read_a_wrapped_data_key() {
    if !splits().await {
        return;
    }
    let created = Mutex::new(Vec::new());
    let store = fresh_store(&created).await;
    let (_app, tenant, _admin, _writer, v1, v2) = two_promoted_pg(&store, "keyread").await;
    live_key(&store, tenant, v1).await;
    live_key(&store, tenant, v2).await;
    for sql in [
        "SELECT wrapped_dek FROM artifact_keys WHERE tenant_id = $1 AND artifact_id = $2",
        "SELECT kek_id FROM artifact_keys WHERE tenant_id = $1 AND artifact_id = $2",
        "SELECT created_at FROM artifact_keys WHERE tenant_id = $1 AND artifact_id = $2",
        "SELECT artifact_keys FROM artifact_keys WHERE tenant_id = $1 AND artifact_id = $2",
        "SELECT artifact_id FROM artifact_keys \
          WHERE tenant_id = $1 AND artifact_id = $2 AND wrapped_dek IS NOT NULL",
        "UPDATE artifact_keys SET wrapped_dek = NULL, destroyed_at = now() \
          WHERE tenant_id = $1 AND artifact_id = $2 RETURNING wrapped_dek",
        "UPDATE artifact_keys SET wrapped_dek = wrapped_dek \
          WHERE tenant_id = $1 AND artifact_id = $2",
        "UPDATE artifact_keys SET kek_id = 'kek-2' WHERE tenant_id = $1 AND artifact_id = $2",
        "INSERT INTO artifact_keys (tenant_id, artifact_id, wrapped_dek, kek_id) \
         VALUES ($1, $2, NULL, 'k') ON CONFLICT DO NOTHING",
        "DELETE FROM artifact_keys WHERE tenant_id = $1 AND artifact_id = $2",
    ] {
        let err = serving_refusal(&store, tenant, sql, v1)
            .await
            .unwrap_or_else(|| panic!("the serving role ran: {sql}"));
        assert!(err.contains("permission denied"), "{sql}: {err}");
    }
    assert_eq!(
        key_state(&store, tenant, v1).await,
        (false, None, "kek-1".to_owned()),
        "nothing the serving role tried changed the key"
    );
    // The one write it holds: the destruction, as an erase makes it.
    assert_eq!(
        serving_refusal(
            &store,
            tenant,
            "UPDATE artifact_keys SET wrapped_dek = NULL, destroyed_at = now() \
              WHERE tenant_id = $1 AND artifact_id = $2 AND destroyed_at IS NULL",
            v2,
        )
        .await,
        None
    );
    assert!(key_state(&store, tenant, v2).await.0);
    drop_dbs(&created).await;
}

#[tokio::test]
async fn the_serving_role_cannot_re_key_a_live_data_key() {
    if !splits().await {
        return;
    }
    let created = Mutex::new(Vec::new());
    let store = fresh_store(&created).await;
    let (_app, tenant, _admin, _writer, v1, _v2) = two_promoted_pg(&store, "rekey").await;
    live_key(&store, tenant, v1).await;
    let err = serving_refusal(
        &store,
        tenant,
        "UPDATE artifact_keys SET wrapped_dek = '\\x0909'::bytea \
          WHERE tenant_id = $1 AND artifact_id = $2",
        v1,
    )
    .await
    .expect("a re-key without a new KEK is refused");
    assert!(err.contains("artifact_keys_guard"), "{err}");
    let row = owner_row(
        &store,
        tenant,
        "SELECT wrapped_dek FROM artifact_keys WHERE tenant_id = $1 AND artifact_id = $2",
        v1,
    )
    .await;
    assert_eq!(row.get::<Vec<u8>, _>(0), vec![1, 2], "the key stays");
    drop_dbs(&created).await;
}

#[tokio::test]
async fn the_serving_role_cannot_un_destroy_a_data_key() {
    if !splits().await {
        return;
    }
    let created = Mutex::new(Vec::new());
    let store = fresh_store(&created).await;
    let (_app, tenant, _admin, _writer, v1, _v2) = two_promoted_pg(&store, "undestroy").await;
    destroyed_key(&store, tenant, v1).await;
    let before = key_state(&store, tenant, v1).await;
    let err = serving_refusal(
        &store,
        tenant,
        "UPDATE artifact_keys SET wrapped_dek = '\\x0909'::bytea, destroyed_at = NULL \
          WHERE tenant_id = $1 AND artifact_id = $2",
        v1,
    )
    .await
    .expect("an un-destroy is refused");
    assert!(err.contains("artifact_keys_guard"), "{err}");
    assert_eq!(key_state(&store, tenant, v1).await, before);
    drop_dbs(&created).await;
}

#[tokio::test]
async fn the_serving_role_cannot_backdate_a_destruction() {
    if !splits().await {
        return;
    }
    let created = Mutex::new(Vec::new());
    let store = fresh_store(&created).await;
    let (_app, tenant, _admin, _writer, v1, v2) = two_promoted_pg(&store, "backdate").await;
    destroyed_key(&store, tenant, v1).await;
    live_key(&store, tenant, v2).await;
    let before = key_state(&store, tenant, v1).await;
    // A destroyed row's time never moves.
    let err = serving_refusal(
        &store,
        tenant,
        "UPDATE artifact_keys SET destroyed_at = destroyed_at - interval '1 day' \
          WHERE tenant_id = $1 AND artifact_id = $2",
        v1,
    )
    .await
    .expect("a backdated destruction is refused");
    assert!(err.contains("artifact_keys_guard"), "{err}");
    assert_eq!(key_state(&store, tenant, v1).await, before);
    // A destruction is stamped with the time of the transaction that makes it.
    let err = serving_refusal(
        &store,
        tenant,
        "UPDATE artifact_keys SET wrapped_dek = NULL, destroyed_at = '2001-01-01T00:00:00Z' \
          WHERE tenant_id = $1 AND artifact_id = $2",
        v2,
    )
    .await
    .expect("a destruction stamped in the past is refused");
    assert!(err.contains("artifact_keys_guard"), "{err}");
    assert_eq!(
        key_state(&store, tenant, v2).await,
        (false, None, "kek-1".to_owned())
    );
    drop_dbs(&created).await;
}

#[tokio::test]
async fn the_lake_writers_re_wrap_and_its_destroy_of_a_destroyed_key_still_run() {
    if !splits().await {
        return;
    }
    let created = Mutex::new(Vec::new());
    let store = fresh_store(&created).await;
    let (_app, tenant, _admin, _writer, v1, v2) = two_promoted_pg(&store, "lakekeys").await;
    live_key(&store, tenant, v1).await;
    destroyed_key(&store, tenant, v2).await;
    let before = key_state(&store, tenant, v2).await;
    // rewrap_key's statement: a new wrapped key under a new KEK.
    owner_exec(
        &store,
        tenant,
        "UPDATE artifact_keys SET wrapped_dek = '\\x0303'::bytea, kek_id = 'kek-2' \
          WHERE tenant_id = $1 AND artifact_id = $2 AND wrapped_dek = '\\x0102'::bytea",
        v1,
    )
    .await;
    assert_eq!(
        key_state(&store, tenant, v1).await,
        (false, None, "kek-2".to_owned())
    );
    // destroy_key's upsert over a row already destroyed writes what it holds.
    owner_exec(
        &store,
        tenant,
        "INSERT INTO artifact_keys (tenant_id, artifact_id, wrapped_dek, kek_id, destroyed_at) \
         VALUES ($1, $2, NULL, 'kek-2', now()) \
         ON CONFLICT (tenant_id, artifact_id) DO UPDATE \
           SET wrapped_dek = NULL, destroyed_at = coalesce(artifact_keys.destroyed_at, now())",
        v2,
    )
    .await;
    assert_eq!(key_state(&store, tenant, v2).await, before);
    // And over a live row it destroys it now.
    owner_exec(
        &store,
        tenant,
        "INSERT INTO artifact_keys (tenant_id, artifact_id, wrapped_dek, kek_id, destroyed_at) \
         VALUES ($1, $2, NULL, 'kek-2', now()) \
         ON CONFLICT (tenant_id, artifact_id) DO UPDATE \
           SET wrapped_dek = NULL, destroyed_at = coalesce(artifact_keys.destroyed_at, now())",
        v1,
    )
    .await;
    assert!(key_state(&store, tenant, v1).await.1.is_some());
    drop_dbs(&created).await;
}

/// A reviewer key used by a person, `used_by: person` and no crew, with one
/// reviewer grant on `node` and its subtree.
async fn person_reviewer_pg(app: &PgApp, admin: &str, key_name: &str, node: Uuid) -> Uuid {
    app.issue_key(
        admin,
        &oml_app::types::IssueKeyRequest {
            profile: None,
            role: Role::Reviewer,
            name: name(key_name),
            principal: key_name.to_owned(),
            used_by: Some(oml_app::domain::UsedBy::Person),
            default_workspace: None,
            crew: None,
            connect_code: false,
            user: None,
            guardrail_scope: None,
            grants: vec![oml_app::types::GrantRequest {
                node: node.into(),
                role: Role::Reviewer,
                deny: Vec::new(),
                covers: Covers::Subtree,
                create: false,
            }],
            expiry: None,
            requests_per_minute: None,
            person: None,
            create_workspaces: Vec::new(),
            binding: None,
        },
    )
    .await
    .expect("issue a person's reviewer key")
    .key_id
}

/// The queue read over Postgres counts each workspace's held instructions
/// and the live person's reviewer keys whose grants and denials confer
/// reviewer there, as the double does (ADR-0080 d16; #435).
#[tokio::test]
async fn the_queue_counts_held_instructions_and_the_person_reviewers_that_may_approve_them() {
    if !splits().await {
        return;
    }
    let created = Mutex::new(Vec::new());
    let store = fresh_store(&created).await;
    let app = app_over_pg(&store);
    let boot = bootstrap_pg(&app, "queue").await;
    let admin = boot.admin_key.value.as_str();
    let crew = workspace_pg(&app, admin, "crew", boot.root_workspace_id).await;
    let team = workspace_pg(&app, admin, "team", crew).await;
    let bots = workspace_pg(&app, admin, "bots", boot.root_workspace_id).await;
    let writer = writer_pg(&app, admin, boot.root_workspace_id).await;
    let dana = person_reviewer_pg(&app, admin, "dana-key", crew).await;
    person_reviewer_pg(&app, admin, "erin-key", team).await;
    // An agent's reviewer key on `bots`: it judges knowledge, not steering.
    reviewer_pg(&app, admin, "bot-key", "bot", bots).await;
    for (idem, kind, node) in [
        ("q-1", MemoryKind::Memory, crew),
        ("q-2", MemoryKind::Steering, crew),
        ("q-3", MemoryKind::Steering, team),
        ("q-4", MemoryKind::Steering, bots),
    ] {
        let mut req = kind_submit(idem, kind, &format!("Rule {idem}."), None, None);
        req.workspace = Some(node.into());
        app.submit_memory(&writer, &req).await.expect("held");
    }
    let caller = app
        .caller(oml_app::types::Bearer::Key(admin))
        .await
        .expect("the admin");
    let counts = |rows: &[oml_app::app::QueueRow]| {
        rows.iter()
            .map(|r| {
                (
                    r.depth.workspace_id,
                    (r.depth.held, r.depth.held_instructions, r.person_reviewers),
                )
            })
            .collect::<BTreeMap<_, _>>()
    };
    let rows = app.review_queue(&caller).await.expect("the queue");
    assert_eq!(
        counts(&rows),
        BTreeMap::from([(crew, (2, 1, 1)), (team, (1, 1, 2)), (bots, (1, 1, 0))])
    );
    // A denial on the ancestor masks `dana` there and below.
    app.deny_key(admin, dana.into(), crew.into())
        .await
        .expect("deny dana");
    let rows = app.review_queue(&caller).await.expect("the queue");
    assert_eq!(
        counts(&rows),
        BTreeMap::from([(crew, (2, 1, 0)), (team, (1, 1, 1)), (bots, (1, 1, 0))])
    );
    drop_dbs(&created).await;
}

// ---------------------------------------------------------------------------
// Documents served by passage through the use cases (ADR-0081 d3, d4)
// ---------------------------------------------------------------------------

/// The pipelines a document recall is checked under: the lead's default
/// and every scan beside it.
const DOCUMENT_PIPELINES: [&str; 5] = [
    "bm25-postings",
    "keyword-any",
    "keyword-all",
    "bm25",
    "bm25-trigram",
];

/// A recall of `query` under `pipeline` cut at `k`, text included.
fn doc_recall(query: &str, pipeline: &str, k: usize) -> oml_app::types::RecallRequest {
    oml_app::types::RecallRequest {
        sources: None,
        timings: false,
        anchor: oml_app::types::AnchorFilter::default(),
        query: query.to_owned(),
        k,
        workspace: None,
        kinds: Vec::new(),
        include_text: true,
        include_unreviewed: Some(false),
        max_tokens: None,
        search: Some(pipeline.to_owned()),
        match_mode: oml_app::search::MatchMode::Any,
        include_expired: false,
        now: None,
        as_of: None,
    }
}

/// A tenant with a crew node, a writer and a reviewer on it, over the
/// serving login.
struct DocumentRig {
    app: PgApp,
    writer: String,
    reviewer: String,
    crew: Uuid,
    admin: String,
    tenant: Uuid,
}

async fn document_rig(store: &PgStore, tenant: &str) -> DocumentRig {
    use oml_app::search::Pipeline;
    let app = app_over_pg(store).with_search(
        oml_app::search::SearchConfig::new(
            &[
                Pipeline::Bm25Postings,
                Pipeline::KeywordAny,
                Pipeline::KeywordAll,
                Pipeline::Bm25,
                Pipeline::Bm25Trigram,
            ],
            Pipeline::Bm25Postings,
        )
        .expect("a configuration"),
    );
    let boot = person_bootstrap_pg(&app, tenant).await;
    let admin = boot.admin_key.value.clone();
    let crew = workspace_pg(&app, &admin, "crew", boot.root_workspace_id).await;
    let writer = writer_pg(&app, &admin, crew).await;
    let reviewer = reviewer_pg(&app, &admin, "docs-reviewer", "dana/reviewer", crew)
        .await
        .value;
    DocumentRig {
        app,
        writer,
        reviewer,
        crew,
        admin,
        tenant: boot.tenant_id,
    }
}

/// `body` written as `kind` by `writer` and approved by `reviewer`; its id.
async fn promoted_pg(
    app: &PgApp,
    writer: &str,
    reviewer: &str,
    idem: &str,
    kind: oml_app::domain::MemoryKind,
    body: &str,
) -> Uuid {
    let id = app
        .submit_memory(writer, &kind_submit(idem, kind, body, None, None))
        .await
        .expect("submit")
        .receipt
        .memory_id;
    app.post_verdict(reviewer, id, oml_app::types::Verdict::Approve, None)
        .await
        .expect("approve");
    id
}

#[tokio::test]
async fn recall_serves_one_hit_per_document_its_best_passage_on_postgres() {
    if !splits().await {
        return;
    }
    let created = Mutex::new(Vec::new());
    let store = fresh_search_store(&created).await;
    let DocumentRig {
        app,
        writer,
        reviewer,
        ..
    } = document_rig(&store, "docs-best").await;
    let body = "# Deploy guide\n\nWhat the guide covers.\n\n## Install\n\n\
                Run the zebra installer with quokka flags.\n\n## Rollback\n\n\
                Undo the zebra install.\n";
    let doc = promoted_pg(&app, &writer, &reviewer, "g1", MemoryKind::Document, body).await;
    let note = promoted_pg(
        &app,
        &writer,
        &reviewer,
        "g2",
        MemoryKind::Memory,
        "The zebra fleet runs quokka.",
    )
    .await;
    for pipeline in DOCUMENT_PIPELINES {
        let recall = app
            .recall(&writer, &doc_recall("zebra quokka", pipeline, 10))
            .await
            .expect("recall");
        let ids: Vec<Uuid> = recall
            .hits
            .iter()
            .map(|h| h.served.memory.memory_id)
            .collect();
        assert!(ids.contains(&note), "{pipeline}: {ids:?}");
        if pipeline == "keyword-all" {
            // Every word in one passage: Install alone.
            assert_eq!(ids.iter().filter(|id| **id == doc).count(), 1, "{pipeline}");
            continue;
        }
        assert_eq!(
            ids.iter().filter(|id| **id == doc).count(),
            1,
            "{pipeline}: one hit for the document: {ids:?}"
        );
        let hit = recall
            .hits
            .iter()
            .find(|h| h.served.memory.memory_id == doc)
            .expect("the document's hit");
        let passage = hit.passage.as_ref().expect("a passage");
        assert_eq!(passage.fragment, "install", "{pipeline}");
        assert_eq!((passage.start_line, passage.end_line), (5, 7), "{pipeline}");
        assert_eq!(passage.heading_path, vec!["Deploy guide", "Install"]);
        assert_eq!(
            hit.served.memory.body,
            "## Install\n\nRun the zebra installer with quokka flags."
        );
        assert_eq!(
            hit.served.memory.body_bytes,
            hit.served.memory.body.len() as u64
        );
        assert_eq!(hit.more_passages, 1, "{pipeline}: Rollback also says zebra");
        assert!(
            hit.uri
                .as_deref()
                .is_some_and(|u| u.ends_with("/doc/deploy-guide?passage=install")),
            "{pipeline}: {:?}",
            hit.uri
        );
    }
    drop_dbs(&created).await;
}

#[tokio::test]
async fn a_section_query_on_a_300_line_document_returns_that_passage_on_postgres() {
    if !splits().await {
        return;
    }
    let created = Mutex::new(Vec::new());
    let store = fresh_search_store(&created).await;
    let DocumentRig {
        app,
        writer,
        reviewer,
        ..
    } = document_rig(&store, "docs-section").await;
    let mut body = String::from("# Operations manual\n");
    for n in 1..=30 {
        body.push_str(&format!("## Section {n}\n\n"));
        for line in 1..=8 {
            if n == 17 && line == 4 {
                body.push_str("Feed the wombat before the night shift.\n");
            } else {
                body.push_str(&format!("Routine step {line} of section {n}.\n"));
            }
        }
    }
    let doc = promoted_pg(&app, &writer, &reviewer, "m1", MemoryKind::Document, &body).await;
    for pipeline in DOCUMENT_PIPELINES {
        let recall = app
            .recall(&writer, &doc_recall("wombat", pipeline, 10))
            .await
            .expect("recall");
        assert_eq!(recall.hits.len(), 1, "{pipeline}");
        let hit = &recall.hits[0];
        assert_eq!(hit.served.memory.memory_id, doc);
        let passage = hit.passage.as_ref().expect("a passage");
        assert_eq!(passage.fragment, "section-17", "{pipeline}");
        assert_eq!((passage.start_line, passage.end_line), (162, 171));
        assert!(hit.served.memory.body.starts_with("## Section 17\n"));
        assert_eq!(hit.more_passages, 0, "{pipeline}");
    }
    drop_dbs(&created).await;
}

#[tokio::test]
async fn a_recall_of_k_10_answers_10_hits_beside_a_document_of_30_matching_passages_on_postgres() {
    if !splits().await {
        return;
    }
    let created = Mutex::new(Vec::new());
    let store = fresh_search_store(&created).await;
    let DocumentRig {
        app,
        writer,
        reviewer,
        ..
    } = document_rig(&store, "docs-k").await;
    let mut body = String::from("# Wombat manual\n\nHow the wombat is kept.\n\n");
    for n in 1..=30 {
        body.push_str(&format!(
            "## Part {n}\n\nThe wombat step {n} is written down.\n\n"
        ));
    }
    let doc = promoted_pg(&app, &writer, &reviewer, "w0", MemoryKind::Document, &body).await;
    for n in 0..20 {
        promoted_pg(
            &app,
            &writer,
            &reviewer,
            &format!("w{}", n + 1),
            MemoryKind::Memory,
            &format!("A wombat note numbered {n} for keeper {}.", n * 7 + 3),
        )
        .await;
    }
    for pipeline in DOCUMENT_PIPELINES {
        let recall = app
            .recall(&writer, &doc_recall("wombat", pipeline, 10))
            .await
            .expect("recall");
        let mut ids: Vec<Uuid> = recall
            .hits
            .iter()
            .map(|h| h.served.memory.memory_id)
            .collect();
        assert_eq!(ids.len(), 10, "{pipeline}: k = 10 answers 10 hits");
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), 10, "{pipeline}: one hit per version");
        let wide = app
            .recall(&writer, &doc_recall("wombat", pipeline, 50))
            .await
            .expect("recall");
        assert_eq!(
            wide.hits.len(),
            21,
            "{pipeline}: 20 memories and the document"
        );
        let hit = wide
            .hits
            .iter()
            .find(|h| h.served.memory.memory_id == doc)
            .expect("the document");
        assert_eq!(
            hit.more_passages, 30,
            "{pipeline}: its intro and 29 parts say wombat"
        );
    }
    drop_dbs(&created).await;
}

/// Migrations 0059 and 0060 over a database at 0058 that holds a document
/// version (ADR-0081 d4; the review's reading R14): 0059 keeps the fold's
/// trigger and refills nothing, 0060 runs outside a transaction and
/// rebuilds the served index on every partition with the ordinal, valid,
/// validates the kind check, and the startup cut gives the document its
/// passages, counted once in `rows` and once per passage in `units`, with
/// no drift, and searched by passage.
#[tokio::test]
async fn migrations_0059_and_0060_apply_over_0058_with_a_document_row_and_count_it_once() {
    let sql = |v: i64| {
        MIGRATOR
            .iter()
            .find(|m| m.version == v)
            .expect("migration")
            .sql
            .to_string()
    };
    let (m59, m60) = (sql(59), sql(60));
    assert!(
        !m59.contains("DROP TRIGGER") && !m59.contains("CREATE TRIGGER memories_search_postings"),
        "0059 replaces the fold's function and keeps its trigger"
    );
    assert!(
        !m59.contains("oml_search_postings_refill(t)"),
        "0059 refills nothing"
    );
    assert!(
        m59.contains("NOT VALID"),
        "0059 adds the kind check unvalidated"
    );
    assert!(
        m60.starts_with("-- no-transaction"),
        "0060 runs outside a transaction"
    );
    for shape in [
        "SET LOCAL lock_timeout = '5s'",
        "ATTACH PARTITION",
        "COMMIT;",
        "VALIDATE CONSTRAINT search_postings_memory_kind",
        "m.kind = 'document'",
    ] {
        assert!(m60.contains(shape), "0060 lacks {shape:?}");
    }
    if !splits().await {
        return;
    }
    let created = Mutex::new(Vec::new());
    let (db, mut conn) = schema_through(&created, 58).await;
    let store = PgStore::connect(&serving_url(&db))
        .await
        .expect("connect")
        .with_owner_url(&owner_url(&db));
    let mut rig = ChainRig::new(596);
    rig.seed_chain(&store, 0).await;
    let tenant = rig.tenant_id;
    let wa = Uuid::from_u128(0xE2);
    let other = Uuid::from_u128(0xE5);
    let doc = Uuid::from_u128(0xF71);
    for (id, body) in [
        (0xF72_u128, "the kangaroo pen is cleaned daily"),
        (0xF73, "the wombat burrow is checked weekly"),
        (
            0xF71,
            "# Kangaroo guide\n\nWhat the guide covers.\n\n## Feeding\n\n\
             The kangaroo eats grass.\n\n## Sleeping\n\nThe kangaroo sleeps by day.\n",
        ),
    ] {
        oml_port_contracts::hold_and_promote(
            &mut rig,
            &store,
            held_memory(tenant, wa, Uuid::from_u128(id), "rita", other, body),
        )
        .await;
    }
    // A document version as a build before 0059 stored it: its row, no
    // passage, no posting.
    let mut owner = PgConnection::connect(&owner_url(&db))
        .await
        .expect("owner connect");
    let mut tx = owner.begin().await.expect("begin");
    sqlx::query("SELECT set_config('oml.tenant_id', $1, true)")
        .bind(tenant.to_string())
        .execute(&mut *tx)
        .await
        .expect("tenant");
    sqlx::query(
        "UPDATE memories SET kind = 'document', document_title = 'Kangaroo guide', format = 'text/markdown', \
                claim_key = 'doc/kangaroo-guide' WHERE tenant_id = $1 AND id = $2",
    )
    .bind(tenant)
    .bind(doc)
    .execute(&mut *tx)
    .await
    .expect("a document row at 0058");
    tx.commit().await.expect("commit");
    drop(owner);
    // Two leads starting at once: the migrator's lock orders the files,
    // and each tenant's cut takes its chain lock, so neither start fails.
    let second = PgStore::connect(&serving_url(&db))
        .await
        .expect("connect")
        .with_owner_url(&owner_url(&db));
    let url = owner_url(&db);
    let (one, two) = tokio::join!(store.migrate(&url), second.migrate(&url));
    one.expect("0059 and 0060 apply over a document row");
    two.expect("a second lead starting at once applies nothing and cuts nothing twice");
    let applied: i64 =
        sqlx::query_scalar("SELECT max(version) FROM _sqlx_migrations WHERE success")
            .fetch_one(&mut conn)
            .await
            .expect("versions");
    assert_eq!(applied, 100, "every migration through 0100_proposer_person");
    let (partitions, attached, valid, carries, validated): (i64, i64, bool, bool, bool) =
        sqlx::query_as(
            "SELECT (SELECT count(*) FROM pg_inherits WHERE inhparent = 'search_postings'::regclass), \
                    (SELECT count(*) FROM pg_inherits WHERE inhparent = 'search_postings_served'::regclass), \
                    (SELECT indisvalid FROM pg_index WHERE indexrelid = 'search_postings_served'::regclass), \
                    EXISTS (SELECT 1 FROM pg_attribute WHERE attrelid = 'search_postings_served'::regclass \
                                                        AND attname = 'ordinal'), \
                    (SELECT convalidated FROM pg_constraint WHERE conname = 'search_postings_memory_kind' \
                                                              AND conrelid = 'search_postings'::regclass)",
        )
        .fetch_one(&mut conn)
        .await
        .expect("the index and the check");
    assert!(partitions >= 1, "the seeded tenant has a partition");
    assert_eq!(
        attached, partitions,
        "one served index per partition, attached"
    );
    assert!(
        valid && carries,
        "the served index is valid and carries the ordinal"
    );
    assert!(validated, "the kind check is validated");
    let mut tx = conn.begin().await.expect("begin");
    sqlx::query("SELECT set_config('oml.tenant_id', $1, true)")
        .bind(tenant.to_string())
        .execute(&mut *tx)
        .await
        .expect("tenant");
    let passages: i64 =
        sqlx::query_scalar("SELECT count(*) FROM document_passages WHERE memory_id = $1")
            .bind(doc)
            .fetch_one(&mut *tx)
            .await
            .expect("passages");
    assert_eq!(
        passages, 3,
        "the startup cut gives the document its passages"
    );
    let (rows, units): (i64, i64) = sqlx::query_as(
        "SELECT rows::int8, units FROM search_workspace_rows \
          WHERE tenant_id = $1 AND kind = 1 AND memory_kind = 3",
    )
    .bind(tenant)
    .fetch_one(&mut *tx)
    .await
    .expect("the document's counts");
    assert_eq!((rows, units), (1, 3), "one version, three units");
    let df: i64 = sqlx::query_scalar(
        "SELECT rows::int8 FROM search_term_rows WHERE tenant_id = $1 AND kind = 1 \
            AND memory_kind = 3 AND token_id = $2",
    )
    .bind(tenant)
    .bind(oml_pg::token_id("kangaroo"))
    .fetch_one(&mut *tx)
    .await
    .expect("kangaroo's count");
    assert_eq!(
        df, 1,
        "the document holds kangaroo once however many passages do"
    );
    tx.rollback().await.expect("rollback");
    let health = store
        .postings_health(tenant)
        .await
        .expect("health")
        .expect("a partition");
    assert_eq!(
        (
            health.unfilled,
            health.served_behind,
            health.workspace_drift,
            health.term_drift
        ),
        (0, 0, 0, 0),
        "{health:?}"
    );
    let found = store
        .retrieve(
            tenant,
            RetrieverKind::Bm25Postings,
            &oml_app::search::CandidateScope {
                reference: None,
                anchor: oml_app::types::AnchorFilter::default(),
                promoted_nodes: vec![wa],
                kinds: vec![
                    MemoryKind::Memory,
                    MemoryKind::DerivedFact,
                    MemoryKind::Document,
                ],
                instructions: Vec::new(),
                counted_kinds: vec![
                    MemoryKind::Memory,
                    MemoryKind::DerivedFact,
                    MemoryKind::Document,
                ],
                own_held: None,
                expired_at: None,
                as_of: None,
            },
            oml_app::search::RetrievalQuery {
                query: "kangaroo",
                match_mode: oml_app::search::MatchMode::Any,
                k: 10,
                sparse: &[],
                window: None,
                within: &[],
            },
        )
        .await
        .expect("retrieve");
    let d = found
        .candidates
        .iter()
        .find(|c| c.memory_id == doc)
        .expect("the document is found");
    assert!(d.ordinal >= 0, "by passage");
    // The title is in every passage's search text (R2), so all three say it.
    assert_eq!(d.more_passages, 2, "every passage says kangaroo");
    assert_eq!(health.documents_uncut, 0, "every document is cut");
    // A version whose passages are gone is named by doctor.
    let mut owner = PgConnection::connect(&owner_url(&db))
        .await
        .expect("owner connect");
    let mut tx = owner.begin().await.expect("begin");
    sqlx::query("SELECT set_config('oml.tenant_id', $1, true)")
        .bind(tenant.to_string())
        .execute(&mut *tx)
        .await
        .expect("tenant");
    sqlx::query("DELETE FROM document_passages WHERE tenant_id = $1 AND memory_id = $2")
        .bind(tenant)
        .bind(doc)
        .execute(&mut *tx)
        .await
        .expect("drop the passages");
    tx.commit().await.expect("commit");
    drop(owner);
    let health = store
        .postings_health(tenant)
        .await
        .expect("health")
        .expect("a partition");
    assert_eq!(health.documents_uncut, 1, "doctor names the uncut document");
    drop(conn);
    drop_dbs(&created).await;
}

/// A promoted document erased through the admin fix act leaves nothing that
/// was cut or derived from its text (ADR-0081 d3; ADR-0089 d16; ADR-0005
/// d2): its passages, its lexical and its sparse postings, its sparse
/// queue entry, its words in the vocabulary and its counts all go with the
/// body, and recall finds it in no pipeline.
#[tokio::test]
async fn a_documents_passages_postings_words_and_sparse_entries_go_with_its_erasure() {
    if !splits().await {
        return;
    }
    let created = Mutex::new(Vec::new());
    let store = fresh_search_store(&created).await;
    let DocumentRig {
        app,
        writer,
        reviewer,
        crew,
        admin,
        tenant,
    } = document_rig(&store, "docs-erase").await;
    store
        .sparse_backfill(tenant, 1_000)
        .await
        .expect("sparse on");
    let body = "# Echidna guide\n\nWhat the guide covers.\n\n## Feeding\n\n\
                The echidna eats ants.\n\n## Sleeping\n\nThe echidna sleeps in logs.\n";
    let doc = promoted_pg(&app, &writer, &reviewer, "e1", MemoryKind::Document, body).await;
    oml_port_contracts::encode_sparse_backlog(&store).await;
    let left = || async {
        let mut owner = owner_conn(&store).await;
        let mut tx = owner.begin().await.expect("begin");
        sqlx::query("SELECT set_config('oml.tenant_id', $1, true)")
            .bind(tenant.to_string())
            .execute(&mut *tx)
            .await
            .expect("tenant");
        let row: (i64, i64, i64, i64, i64, i64) = sqlx::query_as(
            "SELECT (SELECT count(*) FROM document_passages WHERE tenant_id = $1 AND memory_id = $2), \
                    (SELECT count(*) FROM search_postings \
                      WHERE tenant_id = $1 AND memory_id = $2 AND kind = 1), \
                    (SELECT count(*) FROM search_postings \
                      WHERE tenant_id = $1 AND memory_id = $2 AND kind = 2), \
                    (SELECT count(*) FROM search_sparse_queue WHERE tenant_id = $1 AND memory_id = $2), \
                    (SELECT count(*) FROM search_vocabulary \
                      WHERE tenant_id = $1 AND workspace_id = $3 AND word = 'echidna'), \
                    (SELECT count(*) FROM search_workspace_rows WHERE tenant_id = $1 AND memory_kind = 3)",
        )
        .bind(tenant)
        .bind(doc)
        .bind(crew)
        .fetch_one(&mut *tx)
        .await
        .expect("what is left");
        tx.rollback().await.expect("rollback");
        row
    };
    let (passages, lexical, sparse, queued, words, counts) = left().await;
    assert_eq!(passages, 3, "three passages");
    assert!(
        lexical > 0 && sparse > 0,
        "lexical {lexical} and sparse {sparse} postings"
    );
    assert_eq!(queued, 0, "encoded, off the queue");
    assert_eq!((words, counts), (1, 1), "its words and its counts");
    fix_pg(&app, admin.as_str(), oml_app::types::FixAct::Erase, doc)
        .await
        .expect("erase");
    assert_eq!(
        left().await,
        (0, 0, 0, 0, 0, 0),
        "passages, postings, the queue, the vocabulary and the counts go with the body"
    );
    for pipeline in DOCUMENT_PIPELINES {
        let recall = app
            .recall(&writer, &doc_recall("echidna", pipeline, 10))
            .await
            .expect("recall");
        assert!(
            recall.hits.is_empty(),
            "{pipeline}: {:?}",
            recall.hits.len()
        );
    }
    drop_dbs(&created).await;
}

/// An open investigation's read count only grows: the serving role may
/// count a read and may never reset or lower the count, which the guard of
/// 0063 refuses (ADR-0089 d10).
#[tokio::test]
async fn an_open_investigations_read_count_never_goes_down() {
    if !splits().await {
        return;
    }
    let created = Mutex::new(Vec::new());
    let store = fresh_store(&created).await;
    let (_app, tenant, _admin, _writer, _v1, _v2) = two_promoted_pg(&store, "readsguard").await;
    let investigation = Uuid::from_u128(0x4981);
    owner_exec(
        &store,
        tenant,
        "INSERT INTO admin_investigations (tenant_id, id, key_id, reason, opened_at, opened_seq) \
         VALUES ($1, $2, $2, 'ticket', now(), 1)",
        investigation,
    )
    .await;
    let count =
        "UPDATE admin_investigations SET reads = reads + 2 WHERE tenant_id = $1 AND id = $2";
    assert_eq!(
        serving_refusal(&store, tenant, count, investigation).await,
        None
    );
    for sql in [
        "UPDATE admin_investigations SET reads = 0 WHERE tenant_id = $1 AND id = $2",
        "UPDATE admin_investigations SET reads = reads - 1 WHERE tenant_id = $1 AND id = $2",
    ] {
        let err = serving_refusal(&store, tenant, sql, investigation)
            .await
            .unwrap_or_else(|| panic!("an open investigation's count went down: {sql}"));
        assert!(err.contains("admin_investigations_guard"), "{sql}: {err}");
    }
    drop_dbs(&created).await;
}

/// F4 of the fourth review of #498: an inserted key carries no link and no
/// pending link, and the guard's one exception, the bootstrap ceremony's
/// link of its own first admin key, is reached only while that key is its
/// tenant's only one; on an established tenant the ceremony's key itself,
/// like any other key no key issued, is refused a direct link
/// (0064's api_keys_link_guard; ADR-0085 d16, the operator's decision of
/// 2026-11-20).
#[tokio::test]
async fn the_serving_role_inserts_no_linked_key_and_links_the_ceremony_key_only_while_it_is_alone()
{
    if !splits().await {
        return;
    }
    let created = Mutex::new(Vec::new());
    let store = fresh_store(&created).await;
    let (_app, tenant, _admin, _writer, _v1, _v2) = two_promoted_pg(&store, "linkinsert").await;
    for sql in [
        "INSERT INTO api_keys (id, tenant_id, role, principal, used_by, issued_by, issued_seq, \
         credential, linked_user_id) \
         SELECT $2, $1, 'reviewer', 'p', 'person', k.id, 1, 'bearer', gen_random_uuid() \
         FROM api_keys k WHERE k.tenant_id = $1 AND k.issued_by IS NULL AND k.role = 'admin'",
        "INSERT INTO api_keys (id, tenant_id, role, principal, used_by, issued_by, issued_seq, \
         credential, link_pending_user_id) \
         SELECT $2, $1, 'reviewer', 'p', 'person', k.id, 1, 'bearer', gen_random_uuid() \
         FROM api_keys k WHERE k.tenant_id = $1 AND k.issued_by IS NULL AND k.role = 'admin'",
    ] {
        let err = serving_refusal(&store, tenant, sql, Uuid::from_u128(0x4F01))
            .await
            .unwrap_or_else(|| panic!("the serving role inserted a linked key: {sql}"));
        assert!(err.contains("api_keys_link_guard"), "{sql}: {err}");
    }
    let ceremony: Uuid = {
        let mut tx = store.pool().begin().await.expect("begin");
        sqlx::query("SELECT set_config('oml.tenant_id', $1, true)")
            .bind(tenant.to_string())
            .execute(&mut *tx)
            .await
            .expect("tenant");
        let id = sqlx::query_scalar(
            "SELECT id FROM api_keys WHERE tenant_id = $1 AND issued_by IS NULL \
             AND role = 'admin' AND linked_user_id IS NULL",
        )
        .bind(tenant)
        .fetch_one(&mut *tx)
        .await
        .expect("the ceremony's unlinked admin key");
        tx.commit().await.expect("commit");
        id
    };
    let direct =
        "UPDATE api_keys SET linked_user_id = gen_random_uuid() WHERE tenant_id = $1 AND id = $2";
    let err = serving_refusal(&store, tenant, direct, ceremony)
        .await
        .expect("the ceremony's key beside other keys is refused a direct link");
    assert!(err.contains("api_keys_link_guard"), "{err}");
    drop_dbs(&created).await;
}

/// A key comes to act for a person only through that person (the
/// operator's decision of 2026-11-19; ADR-0085 d16): the serving role may
/// not set a key's link directly, nor accept a pending link to another root
/// than the one pending, nor change a key's issuer, which marks the
/// bootstrap ceremony's key; 0064's guard refuses each. An acceptance of the
/// pending link and an unlink pass.
#[tokio::test]
async fn the_serving_role_links_a_key_to_a_person_only_through_an_acceptance() {
    if !splits().await {
        return;
    }
    let created = Mutex::new(Vec::new());
    let store = fresh_store(&created).await;
    let (_app, tenant, _admin, _writer, _v1, _v2) = two_promoted_pg(&store, "linkguard").await;
    let key: Uuid = {
        let mut tx = store.pool().begin().await.expect("begin");
        sqlx::query("SELECT set_config('oml.tenant_id', $1, true)")
            .bind(tenant.to_string())
            .execute(&mut *tx)
            .await
            .expect("tenant");
        let id = sqlx::query_scalar(
            "SELECT id FROM api_keys WHERE tenant_id = $1 AND issued_by IS NOT NULL \
             AND credential = 'bearer' AND user_root_id IS NULL ORDER BY id LIMIT 1",
        )
        .bind(tenant)
        .fetch_one(&mut *tx)
        .await
        .expect("a tenant key an admin issued");
        tx.commit().await.expect("commit");
        id
    };
    for sql in [
        "UPDATE api_keys SET linked_user_id = gen_random_uuid() WHERE tenant_id = $1 AND id = $2",
        "UPDATE api_keys SET issued_by = NULL WHERE tenant_id = $1 AND id = $2",
    ] {
        let err = serving_refusal(&store, tenant, sql, key)
            .await
            .unwrap_or_else(|| panic!("the serving role linked a key directly: {sql}"));
        assert!(err.contains("api_keys_link_guard"), "{sql}: {err}");
    }
    let pend = "UPDATE api_keys SET link_pending_user_id = $2 WHERE tenant_id = $1 AND id = $2";
    assert_eq!(serving_refusal(&store, tenant, pend, key).await, None);
    let elsewhere = "UPDATE api_keys SET linked_user_id = gen_random_uuid(), \
                     link_pending_user_id = NULL WHERE tenant_id = $1 AND id = $2";
    let err = serving_refusal(&store, tenant, elsewhere, key)
        .await
        .expect("an acceptance to another root is refused");
    assert!(err.contains("api_keys_link_guard"), "{err}");
    for sql in [
        "UPDATE api_keys SET linked_user_id = link_pending_user_id, \
         link_pending_user_id = NULL WHERE tenant_id = $1 AND id = $2",
        "UPDATE api_keys SET linked_user_id = NULL WHERE tenant_id = $1 AND id = $2",
    ] {
        assert_eq!(
            serving_refusal(&store, tenant, sql, key).await,
            None,
            "{sql}"
        );
    }
    drop_dbs(&created).await;
}

/// The serving role settles a fix once and closes an investigation once,
/// and rewrites nothing either recorded: column grants keep the recorded
/// columns out of its reach, and the guards of 0063 and 0064 refuse a
/// second settlement and a second close (ADR-0089 d3, d8, d10).
#[tokio::test]
async fn the_serving_role_settles_a_fix_once_and_closes_an_investigation_once() {
    if !splits().await {
        return;
    }
    let created = Mutex::new(Vec::new());
    let store = fresh_store(&created).await;
    let (_app, tenant, _admin, _writer, _v1, _v2) = two_promoted_pg(&store, "fixguard").await;
    let fix = Uuid::from_u128(0x4980);
    owner_exec(
        &store,
        tenant,
        "INSERT INTO admin_fixes (tenant_id, id, act, target_id, workspace_id, claim_key, \
                reason, loosens_guardrail, admin_key_id, lifecycle_event_id, fixed_at, fixed_seq, \
                admin_person) \
         VALUES ($1, $2, 'demote', $2, $2, 'k', 'ticket', false, $2, $2, now(), 1, 'ada')",
        fix,
    )
    .await;
    owner_exec(
        &store,
        tenant,
        "INSERT INTO admin_investigations (tenant_id, id, key_id, reason, opened_at, opened_seq) \
         VALUES ($1, $2, $2, 'ticket', now(), 1)",
        fix,
    )
    .await;
    for sql in [
        "UPDATE admin_fixes SET reason = 'other' WHERE tenant_id = $1 AND id = $2",
        "UPDATE admin_fixes SET admin_key_id = $2 WHERE tenant_id = $1 AND id = $2",
        "UPDATE admin_fixes SET served_id = $2 WHERE tenant_id = $1 AND id = $2",
        "UPDATE admin_fixes SET admin_person = 'bob' WHERE tenant_id = $1 AND id = $2",
        "DELETE FROM admin_fixes WHERE tenant_id = $1 AND id = $2",
        "UPDATE admin_investigations SET reason = 'other' WHERE tenant_id = $1 AND id = $2",
        "UPDATE admin_investigations SET key_id = $2 WHERE tenant_id = $1 AND id = $2",
        "DELETE FROM admin_investigations WHERE tenant_id = $1 AND id = $2",
    ] {
        let err = serving_refusal(&store, tenant, sql, fix)
            .await
            .unwrap_or_else(|| panic!("the serving role ran: {sql}"));
        assert!(err.contains("permission denied"), "{sql}: {err}");
    }
    let settle = "UPDATE admin_fixes SET state = 'confirmed', settled_by_key_id = $2, \
                   settled_same_user = false, settled_at = now(), settled_seq = 2 \
                   WHERE tenant_id = $1 AND id = $2";
    assert_eq!(serving_refusal(&store, tenant, settle, fix).await, None);
    let err = serving_refusal(
        &store,
        tenant,
        "UPDATE admin_fixes SET state = 'reverted' WHERE tenant_id = $1 AND id = $2",
        fix,
    )
    .await
    .expect("a settled fix moves no further");
    assert!(err.contains("admin_fixes_guard"), "{err}");
    let close = "UPDATE admin_investigations SET closed_at = now(), closed_seq = 3 \
                  WHERE tenant_id = $1 AND id = $2";
    assert_eq!(serving_refusal(&store, tenant, close, fix).await, None);
    for sql in [
        close,
        "UPDATE admin_investigations SET reads = reads + 1 WHERE tenant_id = $1 AND id = $2",
    ] {
        let err = serving_refusal(&store, tenant, sql, fix)
            .await
            .unwrap_or_else(|| panic!("a closed investigation changed: {sql}"));
        assert!(err.contains("admin_investigations_guard"), "{sql}: {err}");
    }
    drop_dbs(&created).await;
}

/// `person_disabled` over the serving login under forced row security
/// answers true for a person disabled in their own tenant, and false for
/// the same user name, enabled, in another tenant, and for a name no entry
/// holds: R1 and R4 read a person's standing through it (ADR-0085 R4 of
/// 2026-12-01; ADR-0068 d8; finding r3-new-2).
#[tokio::test]
async fn person_disabled_answers_for_its_own_tenant_alone_under_row_security() {
    if !splits().await {
        return;
    }
    let created = Mutex::new(Vec::new());
    let store = fresh_store(&created).await;
    let app = app_over_pg(&store);
    let acme = bootstrap_pg(&app, "acme").await;
    let globex = bootstrap_pg(&app, "globex").await;
    for (boot, email) in [(&acme, "ops@acme.example"), (&globex, "ops@globex.example")] {
        app.allow_web_email(
            boot.admin_key.value.as_str(),
            &oml_app::types::WebEmailRequest {
                email: oml_app::domain::web::Email::parse(email).expect("an email"),
                user: name("ops"),
                admin: false,
            },
        )
        .await
        .expect("the entry");
    }
    let admin = app
        .caller(oml_app::types::Bearer::Key(acme.admin_key.value.as_str()))
        .await
        .expect("acme's admin");
    app.disable_web_user_with_reason(&admin, &name("ops"), Some("ops left"))
        .await
        .expect("ops is disabled in acme");
    assert!(
        store
            .person_disabled(acme.tenant_id, &name("ops"))
            .await
            .expect("a read"),
        "disabled in acme"
    );
    assert!(
        !store
            .person_disabled(globex.tenant_id, &name("ops"))
            .await
            .expect("a read"),
        "the same name stays enabled in globex"
    );
    assert!(
        !store
            .person_disabled(acme.tenant_id, &name("nobody"))
            .await
            .expect("a read"),
        "a name no entry holds"
    );
    drop_dbs(&created).await;
}

/// A tenant key `pat` holds in the tenant `admin` bootstraps, linked to
/// pat by the console admin ops and accepted from pat's console: its id,
/// its value and ops's admin caller.
async fn pats_linked_key(
    app: &PgApp,
    admin: &str,
    team: Uuid,
    domain: &str,
) -> (Uuid, String, oml_app::app::Caller) {
    use oml_app::app::Capacity;
    use oml_app::types::Bearer;
    let session = |user: &'static str, is_admin: bool| async move {
        let (entry, _) = app
            .allow_web_email(
                admin,
                &oml_app::types::WebEmailRequest {
                    email: oml_app::domain::web::Email::parse(&format!("{user}@{domain}"))
                        .expect("an email"),
                    user: name(user),
                    admin: is_admin,
                },
            )
            .await
            .expect("the entry is added");
        app.web_ensure_keys(&entry).await.expect("the session keys");
        let token = app
            .web_session_open(&entry, 3600, None)
            .await
            .expect("the session opens")
            .token;
        app.web_session(&token)
            .await
            .expect("a read")
            .expect("a live session")
    };
    let ops = session("ops", true).await;
    let ops = app
        .web_caller(&ops, Capacity::Admin)
        .await
        .expect("the console admin");
    let pat = session("pat", false).await;
    let key = app
        .issue_key(
            admin,
            &oml_app::types::IssueKeyRequest {
                profile: None,
                role: Role::Reader,
                name: name("pat-team"),
                principal: "pat/team".to_owned(),
                used_by: Some(oml_app::domain::UsedBy::Person),
                default_workspace: Some(team.into()),
                crew: None,
                grants: vec![oml_app::types::GrantRequest {
                    node: team.into(),
                    role: Role::Reader,
                    deny: Vec::new(),
                    covers: Covers::Subtree,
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
            },
        )
        .await
        .expect("pat's tenant key");
    app.link_key_to_person(
        Bearer::Session(&ops),
        key.key_id.into(),
        &name("pat"),
        Some("the person holds this key"),
    )
    .await
    .expect("linked, pending");
    let web = app
        .web_caller(&pat, Capacity::Web)
        .await
        .expect("pat's console");
    app.accept_key_link(Bearer::Session(&web), key.key_id.into())
        .await
        .expect("pat accepts");
    (key.key_id, key.value, ops)
}

/// A console caller of `capacity` for `user`, from a session opened now.
async fn pg_caller(
    app: &PgApp,
    store: &PgStore,
    user: &str,
    domain: &str,
    capacity: oml_app::app::Capacity,
) -> oml_app::app::Caller {
    let entry = oml_app::ports::WebStore::web_entry_by_email(
        store,
        &oml_app::domain::web::Email::parse(&format!("{user}@{domain}"))
            .expect("an email")
            .digest(),
    )
    .await
    .expect("a read")
    .expect("the entry");
    let token = app
        .web_session_open(&entry, 3600, None)
        .await
        .expect("the session opens")
        .token;
    let session = app
        .web_session(&token)
        .await
        .expect("a read")
        .expect("a live session");
    app.web_caller(&session, capacity)
        .await
        .expect("the caller")
}

/// On PostgreSQL a reversed disable of an admin person returns the person's
/// linked key past the link guard, to the root of the person it was
/// re-linked from, and keeps the window the re-link held it (ADR-0097 S11;
/// migration 0098's guard and window; the fix lane's readings F2 and F7).
#[tokio::test]
async fn a_reversed_disable_returns_the_key_past_the_link_guard_and_keeps_its_window() {
    use oml_app::app::Capacity;
    use oml_app::types::Bearer;
    if !splits().await {
        return;
    }
    let created = Mutex::new(Vec::new());
    let store = fresh_store(&created).await;
    let clock = FixedClock::new();
    let app: PgApp = App::new(
        store.clone(),
        MemSigner::new(oml_port_contracts::TEST_SEED),
        clock.clone(),
        SeqIdGen::new(),
        MarkerScanner::default(),
    );
    let acme = bootstrap_pg(&app, "acme").await;
    let admin = acme.admin_key.value.as_str();
    let team = workspace_pg(&app, admin, "team", acme.root_workspace_id).await;
    let (_, _, ops) = pats_linked_key(&app, admin, team, "acme.example").await;
    let (dee, _) = app
        .allow_web_email(
            admin,
            &oml_app::types::WebEmailRequest {
                email: oml_app::domain::web::Email::parse("dee@acme.example").expect("an email"),
                user: name("dee"),
                admin: true,
            },
        )
        .await
        .expect("dee, a second admin person");
    app.web_ensure_keys(&dee).await.expect("dee's session keys");
    let key = app
        .issue_key_with_reason(
            admin,
            &oml_app::types::IssueKeyRequest {
                profile: None,
                role: Role::Reader,
                name: name("dee-team"),
                principal: "dee/team".to_owned(),
                used_by: Some(oml_app::domain::UsedBy::Person),
                default_workspace: Some(team.into()),
                crew: None,
                grants: vec![oml_app::types::GrantRequest {
                    node: team.into(),
                    role: Role::Reader,
                    deny: Vec::new(),
                    covers: Covers::Subtree,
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
            },
            Some("dee's key"),
        )
        .await
        .expect("dee's key");
    app.link_key_to_person(
        Bearer::Session(&ops),
        key.key_id.into(),
        &name("dee"),
        Some("dee holds it"),
    )
    .await
    .expect("linked, pending");
    let dee_web = pg_caller(&app, &store, "dee", "acme.example", Capacity::Web).await;
    app.accept_key_link(Bearer::Session(&dee_web), key.key_id.into())
        .await
        .expect("dee accepts");
    app.disable_web_user_relinking(&ops, &name("dee"), None, Some("dee left"))
        .await
        .expect("dee is disabled and the key passes to ops");
    let tenant = acme.tenant_id;
    let disable = store
        .admin_acts(tenant, None)
        .await
        .expect("acts")
        .into_iter()
        .find(|a| a.act.as_str() == "disable_admin")
        .expect("the disable");
    let relinked = store
        .key(tenant, key.key_id)
        .await
        .expect("a read")
        .expect("the key")
        .relinked
        .expect("the re-link in force");
    clock.advance(25 * 3600);
    app.operator_settle(tenant, disable.act_id, false)
        .await
        .expect("the operator settles it reversed");
    let settled = store
        .admin_act(tenant, disable.act_id)
        .await
        .expect("a read")
        .expect("the disable");
    assert_eq!(
        settled.effect["outcome"], "reversed",
        "the row records the settlement's outcome"
    );
    let dee_root = store
        .resolve_name(tenant, NamedKind::Workspace, &name("dee"))
        .await
        .expect("a read")
        .expect("dee's root");
    let returned = store
        .key(tenant, key.key_id)
        .await
        .expect("a read")
        .expect("the key");
    assert_eq!(returned.linked_user, Some(dee_root), "back with dee");
    assert!(returned.relinked.is_none());
    let (from, until) = returned.relink_window.expect("the window kept");
    assert_eq!(from, relinked.seq);
    assert!(until > from, "until the reversal's seq");
    drop_dbs(&created).await;
}

/// On PostgreSQL the undo of an accepted re-link back, in the commit of a
/// declined `sole_admin` enable, returns the key past the link guard to the
/// holder, re-linked from the person again by the first act (the fix lane's
/// readings F6 and F8).
#[tokio::test]
async fn a_declined_enable_returns_a_relinked_back_key_past_the_link_guard() {
    use oml_app::app::Capacity;
    use oml_app::types::Bearer;
    if !splits().await {
        return;
    }
    let created = Mutex::new(Vec::new());
    let store = fresh_store(&created).await;
    let app = app_over_pg(&store);
    let acme = bootstrap_pg(&app, "acme").await;
    let admin = acme.admin_key.value.as_str();
    let team = workspace_pg(&app, admin, "team", acme.root_workspace_id).await;
    let (key_id, _, ops) = pats_linked_key(&app, admin, team, "acme.example").await;
    let disabled = app
        .disable_web_user_relinking(&ops, &name("pat"), None, Some("pat left"))
        .await
        .expect("pat is disabled and the key passes to ops");
    let first = disabled.relink.expect("a re-link").act_id;
    let enabled = app
        .enable_web_user(&ops, &name("pat"), None, true)
        .await
        .expect("enabled at once under sole_admin");
    let back = enabled.relink_back[0].act_id;
    let pat_web = pg_caller(&app, &store, "pat", "acme.example", Capacity::Web).await;
    app.accept_relink(Bearer::Session(&pat_web), back)
        .await
        .expect("pat accepts the keys back");
    app.decline_admin_act(Bearer::Session(&ops), enabled.act_id, Some("too soon"))
        .await
        .expect("the enable is declined");
    let tenant = acme.tenant_id;
    let ops_root = store
        .resolve_name(tenant, NamedKind::Workspace, &name("ops"))
        .await
        .expect("a read")
        .expect("ops's root");
    let key = store
        .key(tenant, key_id)
        .await
        .expect("a read")
        .expect("the key");
    assert_eq!(key.linked_user, Some(ops_root), "back with ops");
    let relinked = key.relinked.expect("the first re-link in force again");
    assert_eq!(relinked.from, name("pat"));
    assert_eq!(relinked.act_id, first);
    drop_dbs(&created).await;
}

/// Over the serving login under forced row security, a tenant key linked to
/// a person reads `linked_person_disabled` true once that person is
/// disabled, through each key read: by its value's hash, by a previous
/// value's hash, and by its id; the same-named person's linked key in
/// another tenant still reads false (ADR-0085 R7, the note of 2026-12-04;
/// #587; review finding admin-7).
#[tokio::test]
async fn a_disabled_persons_linked_key_reads_disabled_through_every_key_read_under_row_security() {
    use oml_app::domain::sha256_digest_string;
    if !splits().await {
        return;
    }
    let created = Mutex::new(Vec::new());
    let store = fresh_store(&created).await;
    let app = app_over_pg(&store);
    let acme = bootstrap_pg(&app, "acme").await;
    let globex = bootstrap_pg(&app, "globex").await;
    let acme_admin = acme.admin_key.value.as_str();
    let acme_team = workspace_pg(&app, acme_admin, "team", acme.root_workspace_id).await;
    let globex_team = workspace_pg(
        &app,
        globex.admin_key.value.as_str(),
        "team",
        globex.root_workspace_id,
    )
    .await;
    let (key_id, value, ops) = pats_linked_key(&app, acme_admin, acme_team, "acme.example").await;
    let (other_id, other_value, _) = pats_linked_key(
        &app,
        globex.admin_key.value.as_str(),
        globex_team,
        "globex.example",
    )
    .await;
    let by_hash = |value: String| {
        let store = &store;
        async move {
            store
                .key_by_hash(&sha256_digest_string(value.as_bytes()))
                .await
                .expect("a read")
                .expect("the key")
                .linked_person_disabled
        }
    };
    assert!(!by_hash(value.clone()).await, "pat is enabled");
    // pat's key rotates its own value; the old one resolves by its
    // previous hash inside the grace.
    let rotated = app
        .rotate_key(value.as_str(), key_id.into(), Some(3600))
        .await
        .expect("pat rotates the key");
    // The re-link names heir, whose acceptance it waits on, so pat's key
    // stays linked to pat and R7 reads it disabled (ADR-0097, amendment of
    // 2026-12-05, S4; ADR-0085 R8).
    let heir = app
        .allow_web_email(
            acme_admin,
            &oml_app::types::WebEmailRequest {
                email: oml_app::domain::web::Email::parse("heir@acme.example").expect("an email"),
                user: name("heir"),
                admin: false,
            },
        )
        .await
        .expect("heir's entry")
        .0;
    app.web_ensure_keys(&heir).await.expect("heir's root");
    let disabled = app
        .disable_web_user_relinking(&ops, &name("pat"), Some(&name("heir")), Some("pat left"))
        .await
        .expect("pat is disabled in acme");
    assert_eq!(
        disabled.relink.map(|r| r.state),
        Some(oml_app::domain::admin_act::AdminActState::PendingConfirmation),
        "the re-link waits on heir"
    );
    assert!(by_hash(rotated.value.clone()).await, "by its value's hash");
    let (previous, _) = store
        .key_by_previous_hash(&sha256_digest_string(value.as_bytes()))
        .await
        .expect("a read")
        .expect("the key by its previous value");
    assert!(
        previous.linked_person_disabled,
        "by a previous value's hash"
    );
    let by_id = store
        .key(acme.tenant_id, key_id)
        .await
        .expect("a read")
        .expect("the key");
    assert!(by_id.linked_person_disabled, "by its id");
    assert!(
        !by_hash(other_value).await,
        "the same-named person in globex is enabled"
    );
    let other = store
        .key(globex.tenant_id, other_id)
        .await
        .expect("a read")
        .expect("globex's key");
    assert!(!other.linked_person_disabled, "by its id in globex");
    drop_dbs(&created).await;
}

/// `user`'s console session in the tenant `admin` bootstraps, an admin
/// entry when `is_admin`.
async fn signed_in_pg(
    app: &PgApp,
    admin: &str,
    user: &str,
    is_admin: bool,
) -> oml_app::types::WebSessionRecord {
    let (entry, _) = app
        .allow_web_email(
            admin,
            &oml_app::types::WebEmailRequest {
                email: oml_app::domain::web::Email::parse(&format!("{user}@example.com"))
                    .expect("an email"),
                user: name(user),
                admin: is_admin,
            },
        )
        .await
        .expect("the entry is added");
    app.web_ensure_keys(&entry).await.expect("the session keys");
    let token = app
        .web_session_open(&entry, 3600, None)
        .await
        .expect("the session opens")
        .token;
    app.web_session(&token)
        .await
        .expect("a read")
        .expect("a live session")
}

/// Over PostgreSQL's `SAME_PERSON_OUTSIDE_ROOT`, as over the double: outside
/// alice's root, an unlink of her tenant writer key between its write and
/// the verdict does not lift R2 by person, so her session reviewer is
/// refused, and the row is neither listed nor served to it (ADR-0001 d5;
/// ADR-0085 d16, amended 2026-11-18; #448, #497).
#[tokio::test]
async fn an_unlink_between_the_write_and_the_verdict_keeps_the_persons_reviewer_off_the_row_on_postgres()
 {
    use oml_app::app::Capacity;
    use oml_app::types::Bearer;
    if !splits().await {
        return;
    }
    let created = Mutex::new(Vec::new());
    let store = fresh_store(&created).await;
    let app = app_over_pg(&store);
    let boot = bootstrap_pg(&app, "unlink").await;
    let admin = boot.admin_key.value.as_str();
    let team = workspace_pg(&app, admin, "team", boot.root_workspace_id).await;
    let ops_session = signed_in_pg(&app, admin, "ops", true).await;
    let ops = app
        .web_caller(&ops_session, Capacity::Admin)
        .await
        .expect("the console admin");
    let alice = signed_in_pg(&app, admin, "alice", false).await;
    let writer = app
        .issue_key(
            admin,
            &oml_app::types::IssueKeyRequest {
                profile: None,
                role: Role::Contributor,
                name: name("alice-team"),
                principal: "alice/team".to_owned(),
                used_by: Some(oml_app::domain::UsedBy::Person),
                default_workspace: Some(team.into()),
                crew: None,
                grants: [Role::Submitter, Role::Reader]
                    .into_iter()
                    .map(|role| oml_app::types::GrantRequest {
                        node: team.into(),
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
        .expect("alice's tenant writer key");
    app.link_key_to_person(
        Bearer::Session(&ops),
        writer.key_id.into(),
        &name("alice"),
        Some("the person holds this key"),
    )
    .await
    .expect("linked, pending");
    let web = app
        .web_caller(&alice, Capacity::Web)
        .await
        .expect("alice's console");
    app.accept_key_link(Bearer::Session(&web), writer.key_id.into())
        .await
        .expect("alice accepts");
    let mut req = kind_submit(
        "t9",
        MemoryKind::Memory,
        "The team deploys on Tuesdays.",
        None,
        None,
    );
    req.workspace = Some(team.into());
    let id = app
        .submit_memory(writer.value.as_str(), &req)
        .await
        .expect("held")
        .receipt
        .memory_id;
    app.unlink_key_from_person(Bearer::Session(&ops), writer.key_id.into())
        .await
        .expect("unlinked");
    app.grant_review_capacity(&ops, &name("alice"), team.into())
        .await
        .expect("the review designation");
    let review = app
        .web_caller(&alice, Capacity::Review)
        .await
        .expect("alice-review");
    let err = app
        .post_verdict(
            Bearer::Session(&review),
            id,
            oml_app::types::Verdict::Approve,
            None,
        )
        .await
        .unwrap_err();
    assert!(matches!(err, AppError::SamePerson), "{err:?}");
    let listed = app
        .review_held(
            Bearer::Session(&review),
            &oml_app::types::HeldListingRequest {
                workspace: None,
                author_key: None,
                claim_key_prefix: None,
                cursor: None,
                limit: 50,
                needs: None,
            },
        )
        .await
        .expect("the listing");
    assert!(
        listed.items.iter().all(|i| i.served.memory.memory_id != id),
        "not listed to alice's reviewer"
    );
    assert!(
        app.review_next(Bearer::Session(&review))
            .await
            .expect("serve")
            .is_none(),
        "not served to alice's reviewer"
    );
    drop_dbs(&created).await;
}

/// On PostgreSQL the disable's re-link moves the key past the link guard in
/// one commit: pat's key passes to ops, the acting admin person, paused
/// until rotated, with the re-link recorded on its row; ops's rotation lifts
/// the pause, and the new value authenticates (ADR-0097, amendment of
/// 2026-12-05, S5, S6; migration 0098's link guard).
#[tokio::test]
async fn a_disable_relinks_a_linked_key_past_the_link_guard_and_its_rotation_lifts_the_pause() {
    use oml_app::domain::sha256_digest_string;
    if !splits().await {
        return;
    }
    let created = Mutex::new(Vec::new());
    let store = fresh_store(&created).await;
    let app = app_over_pg(&store);
    let acme = bootstrap_pg(&app, "acme").await;
    let acme_admin = acme.admin_key.value.as_str();
    let team = workspace_pg(&app, acme_admin, "team", acme.root_workspace_id).await;
    let (key_id, value, ops) = pats_linked_key(&app, acme_admin, team, "acme.example").await;
    let disabled = app
        .disable_web_user_relinking(&ops, &name("pat"), None, Some("pat left"))
        .await
        .expect("pat is disabled and the key passes");
    let relink = disabled.relink.expect("a re-link");
    assert_eq!(relink.successor, name("ops"));
    assert_eq!(relink.linked, 1);
    let tenant = acme.tenant_id;
    let key = store
        .key(tenant, key_id)
        .await
        .expect("a read")
        .expect("the key");
    let ops_root = store
        .resolve_name(
            tenant,
            oml_app::domain::name::NamedKind::Workspace,
            &name("ops"),
        )
        .await
        .expect("a read")
        .expect("ops's root");
    assert_eq!(key.linked_user, Some(ops_root), "linked to ops");
    assert_eq!(
        key.suspended.as_ref().map(|s| s.cause),
        Some(oml_app::types::SuspensionCause::Relink)
    );
    let relinked = key.relinked.expect("the re-link on the row");
    assert_eq!(relinked.from, name("pat"));
    assert_eq!(relinked.act_id, relink.act_id);
    assert!(
        store
            .key_by_hash(&sha256_digest_string(value.as_bytes()))
            .await
            .expect("a read")
            .is_some_and(|k| k.suspended.is_some()),
        "the departed person's value resolves paused"
    );
    let rotated = app
        .rotate_key_with_reason(
            oml_app::types::Bearer::Session(&ops),
            key_id.into(),
            None,
            Some("ops holds it now"),
        )
        .await
        .expect("ops rotates it");
    let key = store
        .key(tenant, key_id)
        .await
        .expect("a read")
        .expect("the key");
    assert!(key.suspended.is_none(), "the pause lifted");
    app.whoami(rotated.value.as_str())
        .await
        .expect("the new value authenticates");
}
