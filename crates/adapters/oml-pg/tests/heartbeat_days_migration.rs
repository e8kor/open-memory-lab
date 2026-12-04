//! Migration 0090 (ADR-0097 d19; the amendment of 2026-12-03, answer 35;
//! #531): a database upgraded across it, as its production owner applies it
//! with no tenant bound, makes each day `key_authentications` holds a row
//! for, in any tenant, a heartbeat day, under the forced row security of
//! 0076, and writes nothing else.

use std::sync::atomic::Ordering;

use oml_pg::MIGRATOR;
use oml_test_pg::{DB_N, drop_db, mint_database, owner_url, run_tag};
use sqlx::Connection;
use sqlx::migrate::Migrate;
use sqlx::postgres::PgConnection;
use uuid::Uuid;

/// The migration that adds the heartbeat days.
const HEARTBEAT_DAYS: i64 = 90;

fn db_name(tag: &str) -> String {
    format!(
        "oml_heartbeat_{tag}_{}_{}_{}",
        std::process::id(),
        DB_N.fetch_add(1, Ordering::SeqCst),
        run_tag()
    )
}

#[tokio::test]
async fn the_days_keys_authenticated_before_0090_become_heartbeat_days_in_every_tenant() {
    let db = db_name("upgrade");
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
    for migration in MIGRATOR.iter().filter(|m| m.version < HEARTBEAT_DAYS) {
        conn.apply(migration).await.expect("the migrations apply");
    }
    for (n, (tenant, name, days)) in [
        (
            Uuid::from_u128(0xA090),
            "acme",
            vec!["2026-11-01", "2026-11-03"],
        ),
        (
            Uuid::from_u128(0xB090),
            "globex",
            vec!["2026-11-02", "2026-11-03"],
        ),
    ]
    .into_iter()
    .enumerate()
    {
        sqlx::query("SELECT set_config('oml.tenant_id', $1::text, false)")
            .bind(tenant)
            .execute(&mut conn)
            .await
            .expect("tenant");
        sqlx::query("INSERT INTO tenants (id, name) VALUES ($1, $2)")
            .bind(tenant)
            .bind(name)
            .execute(&mut conn)
            .await
            .expect("tenant row");
        for day in days {
            sqlx::query(
                "INSERT INTO key_authentications (tenant_id, key_id, day, count) \
                 VALUES ($1, $2, ($3)::date, 1)",
            )
            .bind(tenant)
            .bind(Uuid::from_u128(0xC090 + n as u128))
            .bind(day)
            .execute(&mut conn)
            .await
            .expect("an authentication row before 0090");
        }
    }
    // The owner applies the migration with no tenant bound.
    sqlx::query("SELECT set_config('oml.tenant_id', '', false)")
        .execute(&mut conn)
        .await
        .expect("no tenant");
    let migration = MIGRATOR
        .iter()
        .find(|m| m.version == HEARTBEAT_DAYS)
        .expect("0090");
    conn.apply(migration).await.expect("0090 applies");
    let days: Vec<String> = sqlx::query_scalar(
        "SELECT to_char(day, 'YYYY-MM-DD') FROM server_heartbeat_days ORDER BY day",
    )
    .fetch_all(&mut conn)
    .await
    .expect("heartbeat days");
    assert_eq!(
        days,
        ["2026-11-01", "2026-11-02", "2026-11-03"],
        "each tenant's authentication days, each once"
    );
    drop(conn);
    drop_db(&db).await;
}
