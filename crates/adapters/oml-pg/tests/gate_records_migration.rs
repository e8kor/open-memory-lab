//! Migrations 0082 and 0084 (ADR-0086 d3, d6; ADR-0087 d3; decision 15 of
//! 2026-11-29): a database upgraded across them, as its production owner
//! applies them under FORCE row security, keeps every account's activity and
//! every gate record already written, admits the outcomes gates 3 and 4 now
//! record, and still refuses an outcome no gate records.

use std::sync::atomic::Ordering;

use oml_pg::MIGRATOR;
use oml_test_pg::{DB_N, drop_db, mint_database, owner_url, run_tag};
use sqlx::Connection;
use sqlx::migrate::Migrate;
use sqlx::postgres::PgConnection;
use uuid::Uuid;

const TEST_RUNS: i64 = 82;
const RELEASE_GATES: i64 = 83;
const GATE_LISTS: i64 = 84;

fn db_name(tag: &str) -> String {
    format!(
        "oml_gates_{tag}_{}_{}_{}",
        std::process::id(),
        DB_N.fetch_add(1, Ordering::SeqCst),
        run_tag()
    )
}

async fn apply(conn: &mut PgConnection, version: i64) {
    let migration = MIGRATOR
        .iter()
        .find(|m| m.version == version)
        .expect("the migration");
    conn.apply(migration).await.expect("the migration applies");
}

#[tokio::test]
async fn activity_and_gate_records_written_before_the_gates_run_survive_the_upgrade() {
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
    for migration in MIGRATOR.iter().filter(|m| m.version < TEST_RUNS) {
        conn.apply(migration).await.expect("the migrations apply");
    }
    let tenant = Uuid::from_u128(0xA082);
    let (root, account, release) = (
        Uuid::from_u128(0xB082),
        Uuid::from_u128(0xC082),
        Uuid::from_u128(0xD082),
    );
    sqlx::query("SELECT set_config('oml.tenant_id', $1::text, false)")
        .bind(tenant)
        .execute(&mut conn)
        .await
        .expect("tenant");
    for statement in [
        "INSERT INTO tenants (id, name) VALUES ($1, 'acme')",
        "INSERT INTO workspaces (id, tenant_id, parent_id, name, status) \
         VALUES ($2, $1, NULL, 'universe', 'protected')",
        "INSERT INTO account_activity (tenant_id, user_root, day, writes, recalls) \
         VALUES ($1, $3, '2026-11-29', 4, 7)",
        "INSERT INTO releases (tenant_id, id, workspace_id, state, label, manifest_digest, \
                member_count, proposer_key_id, proposed_at, proposed_seq) \
         VALUES ($1, $4, $2, 'proposed', NULL, 'sha256:aa', 0, $3, now(), 1)",
    ] {
        sqlx::query(statement)
            .bind(tenant)
            .bind(root)
            .bind(account)
            .bind(release)
            .execute(&mut conn)
            .await
            .expect("a row written before 0082");
    }
    apply(&mut conn, TEST_RUNS).await;
    let (writes, recalls, runs): (i64, i64, i64) = sqlx::query_as(
        "SELECT writes, recalls, test_runs FROM account_activity WHERE tenant_id = $1",
    )
    .bind(tenant)
    .fetch_one(&mut conn)
    .await
    .expect("the activity row");
    assert_eq!(
        (writes, recalls, runs),
        (4, 7, 0),
        "an account's day keeps its counts and starts at no test runs"
    );
    apply(&mut conn, RELEASE_GATES).await;
    for (gate, outcome) in [("scan", "passed"), ("tests", "not_built")] {
        sqlx::query(
            "INSERT INTO release_gates (tenant_id, release_id, gate, manifest_digest, outcome, \
                    server_version, recorded_at, recorded_seq) \
             VALUES ($1, $2, $3, 'sha256:aa', $4, '0.8.5', now(), 2)",
        )
        .bind(tenant)
        .bind(release)
        .bind(gate)
        .bind(outcome)
        .execute(&mut conn)
        .await
        .expect("a gate record written before 0084");
    }
    apply(&mut conn, GATE_LISTS).await;
    let kept: Vec<(String, String)> = sqlx::query_as(
        "SELECT gate, outcome FROM release_gates WHERE tenant_id = $1 ORDER BY gate",
    )
    .bind(tenant)
    .fetch_all(&mut conn)
    .await
    .expect("the gate records");
    assert_eq!(
        kept,
        vec![
            ("scan".to_owned(), "passed".to_owned()),
            ("tests".to_owned(), "not_built".to_owned())
        ],
        "a release published before the gates ran keeps not_built (decision 1)"
    );
    for outcome in ["failed", "overridden", "off"] {
        sqlx::query(
            "UPDATE release_gates SET outcome = $3, detail = '{}'::jsonb \
              WHERE tenant_id = $1 AND release_id = $2 AND gate = 'tests'",
        )
        .bind(tenant)
        .bind(release)
        .bind(outcome)
        .execute(&mut conn)
        .await
        .expect("an outcome gates 3 and 4 now record");
    }
    let refused = sqlx::query(
        "UPDATE release_gates SET outcome = 'waived' \
          WHERE tenant_id = $1 AND release_id = $2 AND gate = 'tests'",
    )
    .bind(tenant)
    .bind(release)
    .execute(&mut conn)
    .await;
    assert!(refused.is_err(), "no gate records any other outcome");
    let refused = sqlx::query(
        "UPDATE release_gates SET override_record = '[]'::jsonb \
          WHERE tenant_id = $1 AND release_id = $2 AND gate = 'tests'",
    )
    .bind(tenant)
    .bind(release)
    .execute(&mut conn)
    .await;
    assert!(refused.is_err(), "an off gate carries no override");
    drop(conn);
    drop_db(&db).await;
}
