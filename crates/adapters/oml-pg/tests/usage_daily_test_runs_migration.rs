//! Migration 0097 (#554; ADR-0086, note of 2026-12-03): the `test_runs`
//! meter on the ledger. A database upgraded across it, as its production
//! owner applies it under forced row security with no tenant named, fills
//! `usage_daily.test_runs` for every tenant's ledger rows appended before it
//! from that day's `account_activity.test_runs`, each tenant from its own
//! rows, and leaves 0 on a day the activity no longer holds.

use std::sync::atomic::Ordering;

use oml_pg::MIGRATOR;
use oml_test_pg::{DB_N, drop_db, mint_database, owner_url, run_tag};
use sqlx::Connection;
use sqlx::migrate::Migrate;
use sqlx::postgres::PgConnection;
use uuid::Uuid;

/// The migration that adds `usage_daily.test_runs`.
const USAGE_DAILY_TEST_RUNS: i64 = 97;

fn db_name(tag: &str) -> String {
    format!(
        "oml_ledger_runs_{tag}_{}_{}_{}",
        std::process::id(),
        DB_N.fetch_add(1, Ordering::SeqCst),
        run_tag()
    )
}

async fn as_tenant(conn: &mut PgConnection, tenant: Option<Uuid>) {
    sqlx::query("SELECT set_config('oml.tenant_id', $1, false)")
        .bind(tenant.map_or_else(String::new, |t| t.to_string()))
        .execute(&mut *conn)
        .await
        .expect("tenant");
}

/// One ledger row of `root` on `day`, appended before 0097, every count 1.
async fn ledger_row(conn: &mut PgConnection, tenant: Uuid, root: Uuid, day: &str) {
    sqlx::query(
        "INSERT INTO usage_daily (tenant_id, user_root, day, profile, memories, text_bytes, \
           writes, recalls, keys, connections, recorded_at) \
         VALUES ($1, $2, ($3)::date, NULL, 1, 1, 1, 1, 1, 1, now())",
    )
    .bind(tenant)
    .bind(root)
    .bind(day)
    .execute(&mut *conn)
    .await
    .expect("a ledger row");
}

/// `root`'s activity on `day`: one write and `runs` test runs.
async fn activity(conn: &mut PgConnection, tenant: Uuid, root: Uuid, day: &str, runs: i64) {
    sqlx::query(
        "INSERT INTO account_activity (tenant_id, user_root, day, writes, test_runs) \
         VALUES ($1, $2, ($3)::date, 1, $4)",
    )
    .bind(tenant)
    .bind(root)
    .bind(day)
    .bind(runs)
    .execute(&mut *conn)
    .await
    .expect("an activity row");
}

#[tokio::test]
async fn the_ledger_rows_appended_before_0097_take_each_tenants_own_test_runs_of_the_day() {
    let db = db_name("fill");
    if !mint_database(&db).await {
        return;
    }
    let mut conn = PgConnection::connect(&owner_url(&db))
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
    for migration in MIGRATOR
        .iter()
        .filter(|m| m.version < USAGE_DAILY_TEST_RUNS)
    {
        conn.apply(migration).await.expect("the migrations apply");
    }
    let (acme, globex) = (Uuid::from_u128(0xA097), Uuid::from_u128(0xB097));
    let (alice, bob) = (Uuid::from_u128(0xA11CE), Uuid::from_u128(0xB0B));
    for (tenant, name, root, runs) in [(acme, "acme", alice, 3), (globex, "globex", bob, 5)] {
        as_tenant(&mut conn, Some(tenant)).await;
        sqlx::query("INSERT INTO tenants (id, name) VALUES ($1, $2)")
            .bind(tenant)
            .bind(name)
            .execute(&mut conn)
            .await
            .expect("tenant row");
        // A day with runs, a day with none, and a day older than the
        // activity's 62 days, each already rolled up.
        activity(&mut conn, tenant, root, "2026-11-01", runs).await;
        activity(&mut conn, tenant, root, "2026-11-02", 0).await;
        for day in ["2026-08-01", "2026-11-01", "2026-11-02"] {
            ledger_row(&mut conn, tenant, root, day).await;
        }
    }
    // The owner applies 0097 with no tenant named.
    as_tenant(&mut conn, None).await;
    let migration = MIGRATOR
        .iter()
        .find(|m| m.version == USAGE_DAILY_TEST_RUNS)
        .expect("0097");
    conn.apply(migration).await.expect("0097 applies");

    for (tenant, root, runs) in [(acme, alice, 3), (globex, bob, 5)] {
        as_tenant(&mut conn, Some(tenant)).await;
        let rows: Vec<(String, i64, i64)> = sqlx::query_as(
            "SELECT day::text, test_runs, writes FROM usage_daily \
              WHERE tenant_id = $1 AND user_root = $2 ORDER BY day",
        )
        .bind(tenant)
        .bind(root)
        .fetch_all(&mut conn)
        .await
        .expect("the ledger");
        assert_eq!(
            rows,
            vec![
                ("2026-08-01".to_owned(), 0, 1),
                ("2026-11-01".to_owned(), runs, 1),
                ("2026-11-02".to_owned(), 0, 1),
            ],
            "the tenant's own runs of the day, 0 where the activity holds none, the other counts as appended"
        );
    }
    drop(conn);
    drop_db(&db).await;
}
