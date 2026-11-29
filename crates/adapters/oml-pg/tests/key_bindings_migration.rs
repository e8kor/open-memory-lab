//! Migration 0081 (ADR-0085 d7): a database upgraded across it, as its
//! production owner applies it, keeps every key issued before it at `tip`,
//! today's behaviour, by the column's default and without a backfill.

use std::sync::atomic::Ordering;

use oml_pg::MIGRATOR;
use oml_test_pg::{DB_N, drop_db, mint_database, owner_url, run_tag};
use serde_json::{Value, json};
use sqlx::Connection;
use sqlx::migrate::Migrate;
use sqlx::postgres::PgConnection;
use uuid::Uuid;

/// The migration that adds key bindings.
const KEY_BINDINGS: i64 = 81;

fn db_name(tag: &str) -> String {
    format!(
        "oml_bindings_{tag}_{}_{}_{}",
        std::process::id(),
        DB_N.fetch_add(1, Ordering::SeqCst),
        run_tag()
    )
}

#[tokio::test]
async fn keys_issued_before_bindings_keep_tip() {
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
    for migration in MIGRATOR.iter().filter(|m| m.version < KEY_BINDINGS) {
        conn.apply(migration).await.expect("the migrations apply");
    }
    let tenant = Uuid::from_u128(0xA081);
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
    let (agent, person) = (Uuid::from_u128(0xC081), Uuid::from_u128(0xC082));
    for (key, name, used_by) in [
        (agent, "agent-key", "agent"),
        (person, "person-key", "person"),
    ] {
        sqlx::query(
            "INSERT INTO api_keys (id, tenant_id, name, role, principal, issued_seq, credential, used_by) \
             VALUES ($1, $2, $3, 'reader', $3, 1, 'bearer', $4)",
        )
        .bind(key)
        .bind(tenant)
        .bind(name)
        .bind(used_by)
        .execute(&mut conn)
        .await
        .expect("a key issued before 0081");
    }
    let migration = MIGRATOR
        .iter()
        .find(|m| m.version == KEY_BINDINGS)
        .expect("0081");
    conn.apply(migration).await.expect("0081 applies");
    let bindings: Vec<Value> =
        sqlx::query_scalar("SELECT binding FROM api_keys WHERE tenant_id = $1 ORDER BY id")
            .bind(tenant)
            .fetch_all(&mut conn)
            .await
            .expect("bindings");
    assert_eq!(
        bindings,
        vec![json!({"kind": "tip"}), json!({"kind": "tip"})],
        "an agent key issued before bindings keeps tip, as a person's does"
    );
    let refused =
        sqlx::query("UPDATE api_keys SET binding = '{\"kind\":\"candidate\"}' WHERE id = $1")
            .bind(agent)
            .execute(&mut conn)
            .await;
    assert!(refused.is_err(), "no binding names a candidate (D3)");
    drop(conn);
    drop_db(&db).await;
}
