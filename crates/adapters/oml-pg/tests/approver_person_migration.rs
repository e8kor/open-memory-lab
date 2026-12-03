//! Migration 0095 (ADR-0080 d16; #460): every version promoted before it
//! records whether its approving verdict came from a person's reviewer key,
//! read off the journal's review.approve key under each tenant's row
//! security; a `used_by: person` key with a crew is not a person's reviewer
//! key, and a promotion naming no verdict keeps the reading
//! `approver_used_by` gave.

use std::sync::atomic::Ordering;

use oml_pg::MIGRATOR;
use oml_test_pg::{DB_N, drop_db, mint_database, owner_url, run_tag};
use sqlx::migrate::Migrate;
use sqlx::postgres::PgConnection;
use sqlx::{Connection, Executor};
use uuid::Uuid;

/// The migration that records the approver's person.
const APPROVER_PERSON: i64 = 95;

fn db_name(tag: &str) -> String {
    format!(
        "oml_approver_person_{tag}_{}_{}_{}",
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

/// Four promoted instruction tips of one tenant, seeded before the
/// migration with their promotion and approval events: approved by a
/// person's reviewer key, by a `used_by: person` reviewer key with a crew,
/// by an agent's reviewer key, and served by an admin fix whose promotion
/// names no review.approve. After 0095 only the first and the fix's read as
/// a person's approval, so instruction_approvals counts the crew's and the
/// agent's.
#[tokio::test]
async fn migration_0095_records_whether_each_promoted_versions_approver_was_a_persons_reviewer_key()
 {
    let db = db_name("backfill");
    if !mint_database(&db).await {
        return;
    }
    let mut conn = schema_before(&db, APPROVER_PERSON).await;
    let tenant = Uuid::from_u128(0xA095);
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
    let universe = Uuid::from_u128(0xB095);
    sqlx::query(
        "INSERT INTO workspaces (id, tenant_id, parent_id, name, status) \
         VALUES ($1, $2, NULL, 'universe', 'protected')",
    )
    .bind(universe)
    .bind(tenant)
    .execute(&mut conn)
    .await
    .expect("universe");
    let crew = Uuid::from_u128(0xF095);
    sqlx::query("INSERT INTO crews (id, tenant_id, created_at) VALUES ($1, $2, now())")
        .bind(crew)
        .bind(tenant)
        .execute(&mut conn)
        .await
        .expect("crew");
    // (key, role, used_by, crew)
    let keys: [(u128, &str, &str, Option<Uuid>); 4] = [
        (0xC951, "writer", "agent", None),
        (0xC952, "reviewer", "person", None),
        (0xC953, "reviewer", "person", Some(crew)),
        (0xC954, "reviewer", "agent", None),
    ];
    for (n, (id, role, used_by, crew)) in keys.iter().enumerate() {
        sqlx::query(
            "INSERT INTO api_keys (id, tenant_id, name, role, principal, issued_seq, used_by, \
                                   crew_id, credential) \
             VALUES ($1, $2, $3, $4, $3, $5, $6, $7, 'bearer')",
        )
        .bind(Uuid::from_u128(*id))
        .bind(tenant)
        .bind(format!("key-{n}"))
        .bind(*role)
        .bind(i64::try_from(n).expect("small") + 1)
        .bind(*used_by)
        .bind(*crew)
        .execute(&mut conn)
        .await
        .unwrap_or_else(|e| panic!("key {n}: {e}"));
    }
    let author = Uuid::from_u128(0xC951);
    let mut seq = 10_i64;
    let mut journal = async |conn: &mut PgConnection,
                             event_type: &str,
                             key: Option<Uuid>,
                             payload: String| {
        seq += 1;
        let event = Uuid::from_u128(0xE095_0000 + u128::try_from(seq).expect("small"));
        sqlx::query(
            "INSERT INTO journal (tenant_id, seq, event_id, event_type, prev_hash, principal, \
                                  payload, signed_bytes_hash, sig, signed_bytes, api_key_id) \
             VALUES ($1, $2, $3, $4, '\\x00', 'acme', $5::jsonb, '\\x00', '\\x00', '\\x00', $6)",
        )
        .bind(tenant)
        .bind(seq)
        .bind(event)
        .bind(event_type)
        .bind(payload)
        .bind(key)
        .execute(&mut *conn)
        .await
        .unwrap_or_else(|e| panic!("{event_type}: {e}"));
        event
    };
    // (version, the approving key or none for a fix, approver_used_by, what 0095 records)
    let rows: [(u128, Option<u128>, &str, bool); 4] = [
        (0xD951, Some(0xC952), "person", true),
        (0xD952, Some(0xC953), "person", false),
        (0xD953, Some(0xC954), "agent", false),
        (0xD954, None, "person", true),
    ];
    for (n, (id, approver, used_by, _)) in rows.iter().enumerate() {
        let id = Uuid::from_u128(*id);
        let created = journal(
            &mut conn,
            "submission.remember",
            Some(author),
            format!(r#"{{"artifact_id": "{id}"}}"#),
        )
        .await;
        sqlx::query(
            "INSERT INTO memories (id, tenant_id, workspace_id, claim, claim_digest, status, \
                                   created_event_id, claim_key, author_principal, author_key_id, \
                                   version, kind, body_bytes, is_tip, promoted_at, \
                                   approver_used_by, approver_same_user, approved_at) \
             VALUES ($1, $2, $3, 'a rule', '\\x00', 'promoted', $4, $5, 'acme', $6, \
                     1, 'steering', 6, true, now(), $7, false, now())",
        )
        .bind(id)
        .bind(tenant)
        .bind(universe)
        .bind(created)
        .bind(format!("rule-{n}"))
        .bind(author)
        .bind(*used_by)
        .execute(&mut conn)
        .await
        .unwrap_or_else(|e| panic!("memory {n}: {e}"));
        let verdict = match approver {
            Some(key) => {
                journal(
                    &mut conn,
                    "review.approve",
                    Some(Uuid::from_u128(*key)),
                    format!(r#"{{"artifact_id": "{id}", "verdict": "approve"}}"#),
                )
                .await
            }
            None => created,
        };
        journal(
            &mut conn,
            "lifecycle.promote",
            Some(author),
            format!(r#"{{"artifact_id": "{id}", "ratification_event_id": "{verdict}"}}"#),
        )
        .await;
    }
    sqlx::query("SELECT set_config('oml.tenant_id', '', false)")
        .execute(&mut conn)
        .await
        .expect("no tenant");
    let migration = MIGRATOR
        .iter()
        .find(|m| m.version == APPROVER_PERSON)
        .expect("migration 0095");
    conn.apply(migration).await.expect("0095 applies");

    sqlx::query("SELECT set_config('oml.tenant_id', $1::text, false)")
        .bind(tenant)
        .execute(&mut conn)
        .await
        .expect("tenant");
    for (id, _, _, person) in rows {
        let recorded: Option<bool> =
            sqlx::query_scalar("SELECT approver_person FROM memories WHERE id = $1")
                .bind(Uuid::from_u128(id))
                .fetch_one(&mut conn)
                .await
                .expect("the version");
        assert_eq!(recorded, Some(person), "version {id:x}");
    }
    // The count doctor reads: the crew's and the agent's approvals.
    let counted: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM memories WHERE status = 'promoted' AND is_tip \
            AND NOT retirement AND approver_person IS NOT TRUE",
    )
    .fetch_one(&mut conn)
    .await
    .expect("count");
    assert_eq!(counted, 2);
    drop(conn);
    drop_db(&db).await;
}
