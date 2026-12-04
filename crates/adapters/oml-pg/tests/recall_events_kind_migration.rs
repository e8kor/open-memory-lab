//! Migration 0092 (#479; ADR-0054, note of 2026-12-03): a database upgraded
//! across it, as its production owner applies it under forced row security,
//! keeps every recall event recorded before it as kind `recall`, by the
//! column's default and without a backfill, and refuses a resource read that
//! keeps query text or a kind outside the two.

use std::sync::atomic::Ordering;

use oml_pg::MIGRATOR;
use oml_test_pg::{DB_N, drop_db, mint_database, owner_url, run_tag};
use sqlx::Connection;
use sqlx::migrate::Migrate;
use sqlx::postgres::PgConnection;
use uuid::Uuid;

/// The migration that adds `recall_events.kind`.
const RECALL_EVENTS_KIND: i64 = 92;

fn db_name(tag: &str) -> String {
    format!(
        "oml_event_kind_{tag}_{}_{}_{}",
        std::process::id(),
        DB_N.fetch_add(1, Ordering::SeqCst),
        run_tag()
    )
}

/// One event of `tenant`, of `kind` when given, with `text`.
async fn insert(
    conn: &mut PgConnection,
    tenant: Uuid,
    kind: Option<&str>,
    text: Option<&str>,
) -> Result<(), sqlx::Error> {
    let (columns, kind_value) = match kind {
        Some(k) => (", kind", format!(", '{k}'")),
        None => ("", String::new()),
    };
    sqlx::query(&format!(
        "INSERT INTO recall_events (tenant_id, recall_id, created_at, key_id, principal, \
           scope_workspace_id, pipeline, access, query_digest, query_text, hit_ids, \
           hit_scores{columns}) \
         VALUES ($1, gen_random_uuid(), now(), gen_random_uuid(), 'p', gen_random_uuid(), \
           'bm25', 'scan', decode(repeat('00', 32), 'hex'), $2, '{{}}', '{{}}'{kind_value})"
    ))
    .bind(tenant)
    .bind(text)
    .execute(conn)
    .await
    .map(|_| ())
}

/// An owner connection to `db` migrated up to 0092, holding `tenant` and
/// its recall_events partition, bound to that tenant.
async fn before_0092(db: &str, tenant: Uuid) -> PgConnection {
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
    for migration in MIGRATOR.iter().filter(|m| m.version < RECALL_EVENTS_KIND) {
        conn.apply(migration).await.expect("the migrations apply");
    }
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
    sqlx::query(&format!(
        "CREATE TABLE recall_events_t_{} PARTITION OF recall_events FOR VALUES IN ('{tenant}')",
        tenant.simple()
    ))
    .execute(&mut conn)
    .await
    .expect("the tenant's partition");
    conn
}

#[tokio::test]
async fn recall_events_recorded_before_the_kind_stay_recalls_and_a_resource_read_keeps_no_text() {
    let db = db_name("upgrade");
    if !mint_database(&db).await {
        return;
    }
    let tenant = Uuid::from_u128(0xA092);
    let mut conn = before_0092(&db, tenant).await;
    for _ in 0..2 {
        insert(&mut conn, tenant, None, None)
            .await
            .expect("an event recorded before 0092");
    }
    let migration = MIGRATOR
        .iter()
        .find(|m| m.version == RECALL_EVENTS_KIND)
        .expect("0092");
    conn.apply(migration).await.expect("0092 applies");
    let kinds: Vec<String> =
        sqlx::query_scalar("SELECT kind FROM recall_events WHERE tenant_id = $1")
            .bind(tenant)
            .fetch_all(&mut conn)
            .await
            .expect("kinds");
    assert_eq!(
        kinds,
        ["recall", "recall"],
        "every earlier event is a recall"
    );
    // The tenant keeps query text, so the opt-in rule nulls none of it:
    // what refuses a resource read's text is 0092's own check.
    sqlx::query(
        "UPDATE tenants SET telemetry_query_text_since = now() - interval '1 hour' WHERE id = $1",
    )
    .bind(tenant)
    .execute(&mut conn)
    .await
    .expect("the opt-in");
    insert(&mut conn, tenant, None, Some("a query"))
        .await
        .expect("a recall keeps its text when opted in");
    insert(&mut conn, tenant, Some("resource_read"), None)
        .await
        .expect("a resource read with no text");
    assert!(
        insert(&mut conn, tenant, Some("resource_read"), Some("a query"))
            .await
            .is_err(),
        "a resource read keeps no query text"
    );
    assert!(
        insert(&mut conn, tenant, Some("prompt_get"), None)
            .await
            .is_err(),
        "the kind is recall or resource_read"
    );
    drop(conn);
    drop_db(&db).await;
}

/// data-1: sqlx sends a no-transaction file as one query, which PostgreSQL
/// runs as one implicit transaction, so 0092 commits inside its one DO
/// statement: the column and the NOT VALID checks first, then each
/// VALIDATE alone, so no scan runs under the ADD COLUMN's ACCESS EXCLUSIVE
/// lock. The catalog rows each step wrote carry its transaction's id.
#[tokio::test]
async fn migration_0092_validates_each_check_in_a_transaction_of_its_own_after_the_column_commits()
{
    let db = db_name("commits");
    if !mint_database(&db).await {
        return;
    }
    let tenant = Uuid::from_u128(0xA093);
    let mut conn = before_0092(&db, tenant).await;
    insert(&mut conn, tenant, None, None)
        .await
        .expect("an event recorded before 0092");
    let migration = MIGRATOR
        .iter()
        .find(|m| m.version == RECALL_EVENTS_KIND)
        .expect("0092");
    conn.apply(migration).await.expect("0092 applies");
    let column: String = sqlx::query_scalar(
        "SELECT xmin::text FROM pg_attribute \
          WHERE attrelid = 'recall_events'::regclass AND attname = 'kind'",
    )
    .fetch_one(&mut conn)
    .await
    .expect("the column");
    let checks: Vec<(String, String, bool)> = sqlx::query_as(
        "SELECT conname::text, xmin::text, convalidated FROM pg_constraint \
          WHERE conrelid = 'recall_events'::regclass \
            AND conname IN ('recall_events_kind', 'recall_events_resource_read_text') \
          ORDER BY conname",
    )
    .fetch_all(&mut conn)
    .await
    .expect("the checks");
    assert_eq!(checks.len(), 2, "{checks:?}");
    for (name, xmin, validated) in &checks {
        assert!(validated, "{name} is validated");
        assert_ne!(
            xmin, &column,
            "{name} is validated after the column commits"
        );
    }
    assert_ne!(checks[0].1, checks[1].1, "each check is validated alone");
    drop(conn);
    drop_db(&db).await;
}
