//! Migration 0094 (ADR-0083 d15; #487): every version rejected or withdrawn
//! before it keeps the instant of the journal's review.reject or
//! memory.withdrawn naming it, read under each tenant's row security; a held
//! or promoted version, and an ended one whose event the journal does not
//! hold, keep none.

use std::sync::atomic::Ordering;

use oml_pg::MIGRATOR;
use oml_test_pg::{DB_N, drop_db, mint_database, owner_url, run_tag};
use sqlx::migrate::Migrate;
use sqlx::postgres::PgConnection;
use sqlx::{Connection, Executor};
use uuid::Uuid;

/// The migration that keeps the decision instant.
const DECIDED_AT: i64 = 94;

fn db_name(tag: &str) -> String {
    format!(
        "oml_decided_at_{tag}_{}_{}_{}",
        std::process::id(),
        DB_N.fetch_add(1, Ordering::SeqCst),
        run_tag()
    )
}

/// An owner connection to `db` with the migrations before `version` applied.
async fn schema_before(db: &str, version: i64) -> PgConnection {
    let mut conn = PgConnection::connect(&owner_url(db))
        .await
        .expect("connect");
    sqlx::query("SELECT set_config('oml.serving_role', $1, false)")
        .bind(format!("{db}_serving"))
        .execute(&mut conn)
        .await
        .expect("set the serving role");
    conn.ensure_migrations_table()
        .await
        .expect("migrations table");
    for migration in MIGRATOR.iter().filter(|m| m.version < version) {
        conn.apply(migration).await.expect("the migrations apply");
    }
    conn
}

/// A partition of every partitioned table for `tenant`, as the store's
/// tenant DDL makes one (ADR-0034 d11), read off the catalog so a later
/// partitioned table needs no edit here.
async fn partition_for(conn: &mut PgConnection, tenant: Uuid) {
    let tables: Vec<String> = sqlx::query_scalar(
        "SELECT c.relname::text FROM pg_partitioned_table p JOIN pg_class c ON c.oid = p.partrelid \
          WHERE c.relnamespace = 'public'::regnamespace ORDER BY 1",
    )
    .fetch_all(&mut *conn)
    .await
    .expect("partitioned tables");
    let policy = "USING (tenant_id = NULLIF(current_setting('oml.tenant_id', true), '')::uuid) \
                  WITH CHECK (tenant_id = NULLIF(current_setting('oml.tenant_id', true), '')::uuid)";
    for table in tables {
        let p = format!("{table}_t_{}", tenant.simple());
        for statement in [
            format!("CREATE TABLE {p} (LIKE {table} INCLUDING ALL)"),
            format!("ALTER TABLE {p} ENABLE ROW LEVEL SECURITY"),
            format!("ALTER TABLE {p} FORCE ROW LEVEL SECURITY"),
            format!("CREATE POLICY tenant_isolation ON {p} {policy}"),
            format!("ALTER TABLE {table} ATTACH PARTITION {p} FOR VALUES IN ('{tenant}')"),
        ] {
            conn.execute(statement.as_str())
                .await
                .unwrap_or_else(|e| panic!("{statement}: {e}"));
        }
    }
}

/// A seeded version: its id, state, its ending event and instant, and the
/// instant 0094 keeps.
type Seeded = (
    u128,
    &'static str,
    Option<(&'static str, &'static str)>,
    Option<&'static str>,
);

/// Four ended or live versions of one tenant, seeded before the migration
/// with their journal events, each event at its own instant: a rejection, a
/// withdrawal, a held version and a rejection whose event the journal does
/// not hold. After 0094 the first two carry their event's instant and the
/// last two none.
#[tokio::test]
async fn migration_0094_backfills_each_rejected_or_withdrawn_versions_decision_instant_from_the_journal()
 {
    let db = db_name("backfill");
    if !mint_database(&db).await {
        return;
    }
    let mut conn = schema_before(&db, DECIDED_AT).await;
    let tenant = Uuid::from_u128(0xA094);
    sqlx::query("SELECT set_config('oml.tenant_id', $1::text, false)")
        .bind(tenant)
        .execute(&mut conn)
        .await
        .expect("tenant");
    sqlx::query("INSERT INTO tenants (id, name) VALUES ($1, 'acme')")
        .bind(tenant)
        .execute(&mut conn)
        .await
        .expect("tenant row");
    partition_for(&mut conn, tenant).await;
    let universe = Uuid::from_u128(0xB094);
    sqlx::query(
        "INSERT INTO workspaces (id, tenant_id, parent_id, name, status) \
         VALUES ($1, $2, NULL, 'universe', 'protected')",
    )
    .bind(universe)
    .bind(tenant)
    .execute(&mut conn)
    .await
    .expect("universe");
    let author = Uuid::from_u128(0xC094);
    sqlx::query(
        "INSERT INTO api_keys (id, tenant_id, name, role, principal, issued_seq, credential) \
         VALUES ($1, $2, 'agent', 'contributor', 'acme/agent', 1, 'bearer')",
    )
    .bind(author)
    .bind(tenant)
    .execute(&mut conn)
    .await
    .expect("author key");
    let mut seq = 10_i64;
    let mut journal =
        async |conn: &mut PgConnection, event_type: &str, payload: String, at: &str| {
            seq += 1;
            let event = Uuid::from_u128(0xE094_0000 + u128::try_from(seq).expect("small"));
            sqlx::query(
                "INSERT INTO journal (tenant_id, seq, event_id, event_type, prev_hash, principal, \
                                  payload, signed_bytes_hash, sig, signed_bytes, at) \
             VALUES ($1, $2, $3, $4, '\\x00', 'acme/agent', $5::jsonb, '\\x00', '\\x00', '\\x00', \
                     $6::timestamptz)",
            )
            .bind(tenant)
            .bind(seq)
            .bind(event)
            .bind(event_type)
            .bind(payload)
            .bind(at)
            .execute(&mut *conn)
            .await
            .unwrap_or_else(|e| panic!("{event_type}: {e}"));
            event
        };
    // (version, state, its ending event and instant, the instant 0094 keeps)
    let rows: [Seeded; 4] = [
        (
            0xD941,
            "rejected",
            Some(("review.reject", "2026-11-20T10:00:00.000001Z")),
            Some("2026-11-20T10:00:00.000001Z"),
        ),
        (
            0xD942,
            "withdrawn",
            Some(("memory.withdrawn", "2026-11-21T11:30:00.250000Z")),
            Some("2026-11-21T11:30:00.250000Z"),
        ),
        (0xD943, "held", None, None),
        (0xD944, "rejected", None, None),
    ];
    for (n, (id, state, ended, _)) in rows.iter().enumerate() {
        let id = Uuid::from_u128(*id);
        let created = journal(
            &mut conn,
            "submission.remember",
            format!(r#"{{"artifact_id": "{id}"}}"#),
            "2026-11-19T09:00:00.000000Z",
        )
        .await;
        sqlx::query(
            "INSERT INTO memories (id, tenant_id, workspace_id, claim, claim_digest, status, \
                                   created_event_id, claim_key, author_principal, author_key_id, \
                                   version, kind, body_bytes) \
             VALUES ($1, $2, $3, 'a note', '\\x00', $4, $5, $6, 'acme/agent', $7, \
                     1, 'memory', 6)",
        )
        .bind(id)
        .bind(tenant)
        .bind(universe)
        .bind(*state)
        .bind(created)
        .bind(format!("note-{n}"))
        .bind(author)
        .execute(&mut conn)
        .await
        .unwrap_or_else(|e| panic!("memory {n}: {e}"));
        if let Some((event_type, at)) = ended {
            journal(
                &mut conn,
                event_type,
                format!(r#"{{"artifact_id": "{id}", "verdict": "reject"}}"#),
                at,
            )
            .await;
        }
    }
    // The migration runs as the owner with no tenant set, as a start does.
    sqlx::query("SELECT set_config('oml.tenant_id', '', false)")
        .execute(&mut conn)
        .await
        .expect("no tenant");
    let migration = MIGRATOR
        .iter()
        .find(|m| m.version == DECIDED_AT)
        .expect("migration 0094");
    conn.apply(migration).await.expect("0094 applies");

    sqlx::query("SELECT set_config('oml.tenant_id', $1::text, false)")
        .bind(tenant)
        .execute(&mut conn)
        .await
        .expect("tenant");
    for (id, state, _, kept) in rows {
        let decided: Option<String> = sqlx::query_scalar(
            "SELECT to_char(decided_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"') \
               FROM memories WHERE id = $1",
        )
        .bind(Uuid::from_u128(id))
        .fetch_one(&mut conn)
        .await
        .expect("the version");
        assert_eq!(decided.as_deref(), kept, "the {state} version {id:x}");
    }
    // data-3: the column commits before the backfill reads a row, so the
    // backfill never holds the ADD COLUMN's ACCESS EXCLUSIVE lock on
    // memories (0061's shape).
    let column: String = sqlx::query_scalar(
        "SELECT xmin::text FROM pg_attribute \
          WHERE attrelid = 'memories'::regclass AND attname = 'decided_at'",
    )
    .fetch_one(&mut conn)
    .await
    .expect("the column");
    let filled: String =
        sqlx::query_scalar("SELECT xmin::text FROM memories WHERE decided_at IS NOT NULL LIMIT 1")
            .fetch_one(&mut conn)
            .await
            .expect("a filled row");
    assert_ne!(filled, column, "the backfill commits apart from the column");
    drop(conn);
    drop_db(&db).await;
}
