//! Migration 0098 (#603; ADR-0097, amendment of 2026-12-05): the re-link's
//! columns, the `relink` suspension cause and the `relinked_keys` notice. A
//! database upgraded across it, as its production owner applies it under
//! forced row security with no tenant named, keeps every key and notice
//! row as it was, with no re-link recorded, and from then on admits a key
//! paused by a re-link only with its act, and a re-link only whole.

use std::sync::atomic::Ordering;

use oml_pg::MIGRATOR;
use oml_test_pg::{DB_N, drop_db, mint_database, owner_url, run_tag};
use sqlx::Connection;
use sqlx::migrate::Migrate;
use sqlx::postgres::PgConnection;
use uuid::Uuid;

/// The migration that adds the re-link.
const RELINKED_KEYS: i64 = 98;

fn db_name(tag: &str) -> String {
    format!(
        "oml_relinked_keys_{tag}_{}_{}_{}",
        std::process::id(),
        DB_N.fetch_add(1, Ordering::SeqCst),
        run_tag()
    )
}

/// A key row's suspension, re-link and issuer person.
type KeyRow = (
    Option<String>,
    Option<i64>,
    Option<String>,
    Option<Uuid>,
    Option<String>,
);

async fn as_tenant(conn: &mut PgConnection, tenant: Option<Uuid>) {
    sqlx::query("SELECT set_config('oml.tenant_id', $1, false)")
        .bind(tenant.map_or_else(String::new, |t| t.to_string()))
        .execute(&mut *conn)
        .await
        .expect("tenant");
}

#[tokio::test]
async fn the_rows_before_0098_keep_their_state_and_a_relink_pause_needs_its_act() {
    let db = db_name("keep");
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
    for migration in MIGRATOR.iter().filter(|m| m.version < RELINKED_KEYS) {
        conn.apply(migration).await.expect("the migrations apply");
    }
    let (acme, globex) = (Uuid::from_u128(0xA098), Uuid::from_u128(0xB098));
    let mut keys = Vec::new();
    for (tenant, name) in [(acme, "acme"), (globex, "globex")] {
        as_tenant(&mut conn, Some(tenant)).await;
        sqlx::query("INSERT INTO tenants (id, name) VALUES ($1, $2)")
            .bind(tenant)
            .bind(name)
            .execute(&mut conn)
            .await
            .expect("tenant row");
        // A key suspended against an admin, one suspended as unlinked, and
        // an agent key with an issuer person, each seeded before 0098.
        for (n, cause) in [
            (1_u128, Some("against_admin")),
            (2, Some("unlinked")),
            (3, None),
        ] {
            let key = Uuid::from_u128(tenant.as_u128() * 16 + n);
            sqlx::query(
                "INSERT INTO api_keys (id, tenant_id, name, role, principal, issued_seq, \
                   credential, used_by, issuer_person) \
                 VALUES ($1, $2, $3, 'reader', $3, 1, 'bearer', 'agent', 'rhea')",
            )
            .bind(key)
            .bind(tenant)
            .bind(format!("{name}-key-{n}"))
            .execute(&mut conn)
            .await
            .expect("a key");
            if let Some(cause) = cause {
                sqlx::query(
                    "UPDATE api_keys SET suspended_cause = $2, suspended_at = now(), \
                       suspended_act_id = CASE WHEN $2 = 'against_admin' THEN $3 END \
                     WHERE id = $1",
                )
                .bind(key)
                .bind(cause)
                .bind(Uuid::from_u128(0xAC7))
                .execute(&mut conn)
                .await
                .expect("a suspension");
            }
            keys.push((tenant, key, cause));
        }
        sqlx::query(
            "INSERT INTO notices (tenant_id, id, recipient, kind, act_id, detail, created_at, seq) \
             VALUES ($1, $2, 'alice', 'settlement', NULL, '{}'::jsonb, now(), 1)",
        )
        .bind(tenant)
        .bind(Uuid::from_u128(tenant.as_u128() + 1))
        .execute(&mut conn)
        .await
        .expect("a notice");
    }
    // The owner applies 0098 with no tenant named.
    as_tenant(&mut conn, None).await;
    let migration = MIGRATOR
        .iter()
        .find(|m| m.version == RELINKED_KEYS)
        .expect("0098");
    conn.apply(migration).await.expect("0098 applies");

    for (tenant, key, cause) in &keys {
        as_tenant(&mut conn, Some(*tenant)).await;
        let row: KeyRow = sqlx::query_as(
            "SELECT suspended_cause, relinked_seq, relinked_from, relinked_act_id, \
                   issuer_person FROM api_keys WHERE id = $1",
        )
        .bind(key)
        .fetch_one(&mut conn)
        .await
        .expect("the key");
        assert_eq!(row.0.as_deref(), *cause, "its suspension as it was");
        assert_eq!(
            (row.1, row.2, row.3),
            (None, None, None),
            "no re-link recorded"
        );
        assert_eq!(
            row.4.as_deref(),
            Some("rhea"),
            "its issuer person as it was"
        );
    }
    as_tenant(&mut conn, Some(acme)).await;
    let notices: i64 = sqlx::query_scalar("SELECT count(*) FROM notices WHERE tenant_id = $1")
        .bind(acme)
        .fetch_one(&mut conn)
        .await
        .expect("notices");
    assert_eq!(notices, 1, "the tenant's notice stays");
    let agent = keys
        .iter()
        .find(|(t, _, c)| *t == acme && c.is_none())
        .map(|(_, k, _)| *k)
        .expect("the agent key");
    // A relink pause names its act; without one it is refused.
    let refused = sqlx::query(
        "UPDATE api_keys SET suspended_cause = 'relink', suspended_at = now() WHERE id = $1",
    )
    .bind(agent)
    .execute(&mut conn)
    .await;
    assert!(refused.is_err(), "a relink pause without its act");
    sqlx::query(
        "UPDATE api_keys SET suspended_cause = 'relink', suspended_at = now(), \
           suspended_act_id = $2 WHERE id = $1",
    )
    .bind(agent)
    .bind(Uuid::from_u128(0x5E11))
    .execute(&mut conn)
    .await
    .expect("a relink pause with its act");
    // A re-link is recorded whole.
    let partial = sqlx::query("UPDATE api_keys SET relinked_seq = 7 WHERE id = $1")
        .bind(agent)
        .execute(&mut conn)
        .await;
    assert!(partial.is_err(), "a re-link's seq alone");
    sqlx::query(
        "UPDATE api_keys SET relinked_seq = 7, relinked_from = 'rhea', relinked_act_id = $2 \
         WHERE id = $1",
    )
    .bind(agent)
    .bind(Uuid::from_u128(0x5E11))
    .execute(&mut conn)
    .await
    .expect("a whole re-link");
    sqlx::query(
        "INSERT INTO notices (tenant_id, id, recipient, kind, act_id, detail, created_at, seq) \
         VALUES ($1, $2, 'alice', 'relinked_keys', $3, '{}'::jsonb, now(), 2)",
    )
    .bind(acme)
    .bind(Uuid::from_u128(0x5E12))
    .bind(Uuid::from_u128(0x5E11))
    .execute(&mut conn)
    .await
    .expect("the successor's notice kind");
    drop(conn);
    drop_db(&db).await;
}
