//! Migration 0098 (#603; ADR-0097, amendment of 2026-12-05): the re-link's
//! columns, the `relink` suspension cause and the `relinked_keys` notice. A
//! database upgraded across it, as its production owner applies it under
//! forced row security with no tenant named, keeps every key and notice
//! row as it was, with no re-link recorded, and from then on admits a key
//! paused by a re-link only with its act, and a re-link only whole.

use std::sync::atomic::Ordering;

use oml_pg::MIGRATOR;
use oml_test_pg::{DB_N, drop_db, mint_database, owner_url, run_tag};
use sqlx::migrate::Migrate;
use sqlx::postgres::PgConnection;
use sqlx::{Connection, Executor};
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

/// A partition of every partitioned table for `tenant`, as the store's
/// tenant DDL makes one (ADR-0034 d11), read off the catalog.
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

/// A tenant with three user roots and one key accepted-linked to rhea's,
/// every migration applied: the tenant, the roots by name, and the key.
async fn guarded(db: &str) -> (PgConnection, Uuid, [(Uuid, &'static str); 3], Uuid) {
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
    for migration in MIGRATOR.iter() {
        conn.apply(migration).await.expect("the migrations apply");
    }
    let tenant = Uuid::from_u128(0xA0981);
    as_tenant(&mut conn, Some(tenant)).await;
    sqlx::query("INSERT INTO tenants (id, name) VALUES ($1, 'acme')")
        .bind(tenant)
        .execute(&mut conn)
        .await
        .expect("tenant row");
    partition_for(&mut conn, tenant).await;
    let universe = Uuid::from_u128(0xA0982);
    sqlx::query(
        "INSERT INTO workspaces (id, tenant_id, parent_id, name, status, user_root) \
         VALUES ($1, $2, NULL, 'universe', 'protected', false)",
    )
    .bind(universe)
    .bind(tenant)
    .execute(&mut conn)
    .await
    .expect("universe");
    let roots = [
        (Uuid::from_u128(0xA0983), "rhea"),
        (Uuid::from_u128(0xA0984), "alice"),
        (Uuid::from_u128(0xA0985), "mallory"),
    ];
    for (id, name) in roots {
        sqlx::query(
            "INSERT INTO workspaces (id, tenant_id, parent_id, name, status, user_root) \
             VALUES ($1, $2, $3, $4, 'development', true)",
        )
        .bind(id)
        .bind(tenant)
        .bind(universe)
        .bind(name)
        .execute(&mut conn)
        .await
        .expect("a root");
    }
    let key = Uuid::from_u128(0xA0986);
    sqlx::query(
        "INSERT INTO api_keys (id, tenant_id, name, role, principal, issued_seq, credential, \
                               used_by) \
         VALUES ($1, $2, 'rheas-key', 'reviewer', 'rhea', 1, 'bearer', 'person')",
    )
    .bind(key)
    .bind(tenant)
    .execute(&mut conn)
    .await
    .expect("a key");
    for sql in [
        "UPDATE api_keys SET link_pending_user_id = $2 WHERE id = $1",
        "UPDATE api_keys SET linked_user_id = $2, link_pending_user_id = NULL WHERE id = $1",
    ] {
        sqlx::query(sql)
            .bind(key)
            .bind(roots[0].0)
            .execute(&mut conn)
            .await
            .expect("the link");
    }
    (conn, tenant, roots, key)
}

/// An admin act row as its fold writes it.
async fn act_row(
    conn: &mut PgConnection,
    tenant: Uuid,
    id: Uuid,
    act: &str,
    state: &str,
    target: serde_json::Value,
    seq: i64,
) {
    sqlx::query(
        "INSERT INTO admin_acts (tenant_id, id, act, class, target, actor_key_id, state, \
                                 sole_admin, created_at, seq) \
         VALUES ($1, $2, $3, 'widening', $4, $2, $5, false, now(), $6)",
    )
    .bind(tenant)
    .bind(id)
    .bind(act)
    .bind(target)
    .bind(state)
    .bind(seq)
    .execute(&mut *conn)
    .await
    .unwrap_or_else(|e| panic!("act {act}: {e}"));
}

/// The update a re-link's fold runs: the link to `to`, the re-link in force
/// from `from` by `act` at `seq`.
async fn relink_to(
    conn: &mut PgConnection,
    key: Uuid,
    to: Uuid,
    from: &str,
    act: Uuid,
    seq: i64,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE api_keys SET linked_user_id = $2, relinked_seq = $3, relinked_from = $4, \
                             relinked_act_id = $5 WHERE id = $1",
    )
    .bind(key)
    .bind(to)
    .bind(seq)
    .bind(from)
    .bind(act)
    .execute(&mut *conn)
    .await
    .map(|_| ())
}

/// The update a reversal's fold runs: the link to `to`, the re-link cleared.
async fn return_to(conn: &mut PgConnection, key: Uuid, to: Uuid) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE api_keys SET linked_user_id = $2, relinked_seq = NULL, relinked_from = NULL, \
                             relinked_act_id = NULL WHERE id = $1",
    )
    .bind(key)
    .bind(to)
    .execute(&mut *conn)
    .await
    .map(|_| ())
}

/// data-2: the link guard moves a key only on a relink_keys act in effect,
/// folded at or before the update, to the root of the successor it names,
/// from the person it names; a pending or declined act, another root, another
/// person and a later act are each refused.
#[tokio::test]
async fn the_link_guard_moves_a_key_only_to_the_successor_of_a_relink_act_in_effect() {
    let db = db_name("guard_relink");
    if !mint_database(&db).await {
        return;
    }
    let (mut conn, tenant, roots, key) = guarded(&db).await;
    let [(_, _), (alice, _), (mallory, _)] = roots;
    let names = serde_json::json!({ "person": "rhea", "successor": "alice",
                                    "linked": [key.to_string()] });
    let (pending, declined, ok) = (
        Uuid::from_u128(0xAC1),
        Uuid::from_u128(0xAC2),
        Uuid::from_u128(0xAC3),
    );
    act_row(
        &mut conn,
        tenant,
        pending,
        "relink_keys",
        "pending_confirmation",
        names.clone(),
        10,
    )
    .await;
    act_row(
        &mut conn,
        tenant,
        declined,
        "relink_keys",
        "declined",
        names.clone(),
        11,
    )
    .await;
    act_row(&mut conn, tenant, ok, "relink_keys", "effective", names, 20).await;
    for (act, to, from, seq, why) in [
        (pending, alice, "rhea", 30, "an act still pending"),
        (declined, alice, "rhea", 30, "a declined act"),
        (ok, mallory, "rhea", 30, "a root the act does not name"),
        (ok, alice, "sam", 30, "a person the act does not name"),
        (ok, alice, "rhea", 15, "an act folded after the update"),
    ] {
        assert!(
            relink_to(&mut conn, key, to, from, act, seq).await.is_err(),
            "refused: {why}"
        );
    }
    relink_to(&mut conn, key, alice, "rhea", ok, 30)
        .await
        .expect("the act's own move is admitted");
    drop(conn);
    drop_db(&db).await;
}

/// data-1: the link guard returns a re-linked key only to the root of its
/// relinked_from, and only where its re-link was taken with a disable of an
/// admin person settled reversed; a return to a third root, or before the
/// reversal, is refused.
#[tokio::test]
async fn the_link_guard_returns_a_key_only_to_relinked_from_after_a_reversal() {
    let db = db_name("guard_return");
    if !mint_database(&db).await {
        return;
    }
    let (mut conn, tenant, roots, key) = guarded(&db).await;
    let [(rhea, _), (alice, _), (mallory, _)] = roots;
    let (disable, relink) = (Uuid::from_u128(0xAD1), Uuid::from_u128(0xAD2));
    act_row(
        &mut conn,
        tenant,
        disable,
        "disable_admin",
        "effective",
        serde_json::json!({ "user": "rhea" }),
        10,
    )
    .await;
    act_row(
        &mut conn,
        tenant,
        relink,
        "relink_keys",
        "effective",
        serde_json::json!({ "person": "rhea", "successor": "alice",
                            "linked": [key.to_string()],
                            "disable_act_id": disable.to_string() }),
        11,
    )
    .await;
    relink_to(&mut conn, key, alice, "rhea", relink, 12)
        .await
        .expect("re-linked");
    assert!(
        return_to(&mut conn, key, rhea).await.is_err(),
        "refused: the disable is not reversed"
    );
    settle(&mut conn, tenant, disable, "reversed").await;
    assert!(
        return_to(&mut conn, key, mallory).await.is_err(),
        "refused: a root other than relinked_from's"
    );
    return_to(&mut conn, key, rhea)
        .await
        .expect("the return to relinked_from is admitted");
    drop(conn);
    drop_db(&db).await;
}

/// Settles the act `id` with `outcome` on its row, as both settlement paths
/// fold it (data-8).
async fn settle(conn: &mut PgConnection, tenant: Uuid, id: Uuid, outcome: &str) {
    sqlx::query(
        "UPDATE admin_acts SET state = 'settled', \
                effect = effect || jsonb_build_object('outcome', $3::text) \
          WHERE tenant_id = $1 AND id = $2",
    )
    .bind(tenant)
    .bind(id)
    .bind(outcome)
    .execute(&mut *conn)
    .await
    .expect("settled");
}

/// A disable of an admin person and the re-link taken in its commit, which
/// moved `key` from rhea to alice: the two acts' ids.
async fn relinked_with_a_disable(
    conn: &mut PgConnection,
    tenant: Uuid,
    key: Uuid,
    alice: Uuid,
) -> (Uuid, Uuid) {
    let (disable, relink) = (Uuid::from_u128(0xAE1), Uuid::from_u128(0xAE2));
    act_row(
        conn,
        tenant,
        disable,
        "disable_admin",
        "effective",
        serde_json::json!({ "user": "rhea" }),
        10,
    )
    .await;
    act_row(
        conn,
        tenant,
        relink,
        "relink_keys",
        "effective",
        serde_json::json!({ "person": "rhea", "successor": "alice",
                            "linked": [key.to_string()],
                            "disable_act_id": disable.to_string() }),
        11,
    )
    .await;
    relink_to(conn, key, alice, "rhea", relink, 12)
        .await
        .expect("re-linked");
    (disable, relink)
}

/// data-8: an upheld disable, settled with no confirming person as an
/// operator's settlement is, returns no key: the guard reads the outcome
/// the settlement recorded.
#[tokio::test]
async fn the_link_guard_refuses_a_return_after_an_upheld_disable() {
    let db = db_name("guard_upheld");
    if !mint_database(&db).await {
        return;
    }
    let (mut conn, tenant, roots, key) = guarded(&db).await;
    let [(rhea, _), (alice, _), _] = roots;
    let (disable, _) = relinked_with_a_disable(&mut conn, tenant, key, alice).await;
    settle(&mut conn, tenant, disable, "upheld").await;
    assert!(
        return_to(&mut conn, key, rhea).await.is_err(),
        "refused: the disable was upheld"
    );
    drop(conn);
    drop_db(&db).await;
}

/// data-9: a re-link act moves only a key it lists, from its person's root,
/// and never once its disable is settled reversed: a key linked to a third
/// person, and a key a reversal returned, are each refused.
#[tokio::test]
async fn the_link_guard_moves_only_a_key_its_act_lists_and_never_after_a_reversal() {
    let db = db_name("guard_stale");
    if !mint_database(&db).await {
        return;
    }
    let (mut conn, tenant, roots, key) = guarded(&db).await;
    let [(rhea, _), (alice, _), (mallory, _)] = roots;
    let mallorys = Uuid::from_u128(0xA0987);
    sqlx::query(
        "INSERT INTO api_keys (id, tenant_id, name, role, principal, issued_seq, credential, \
                               used_by) \
         VALUES ($1, $2, 'mallorys-key', 'reviewer', 'mallory', 1, 'bearer', 'person')",
    )
    .bind(mallorys)
    .bind(tenant)
    .execute(&mut conn)
    .await
    .expect("mallory's key");
    for sql in [
        "UPDATE api_keys SET link_pending_user_id = $2 WHERE id = $1",
        "UPDATE api_keys SET linked_user_id = $2, link_pending_user_id = NULL WHERE id = $1",
    ] {
        sqlx::query(sql)
            .bind(mallorys)
            .bind(mallory)
            .execute(&mut conn)
            .await
            .expect("mallory's link");
    }
    let (disable, relink) = relinked_with_a_disable(&mut conn, tenant, key, alice).await;
    assert!(
        relink_to(&mut conn, mallorys, alice, "rhea", relink, 20)
            .await
            .is_err(),
        "refused: a key the act does not list, linked to another person"
    );
    settle(&mut conn, tenant, disable, "reversed").await;
    return_to(&mut conn, key, rhea)
        .await
        .expect("the reversal returns it");
    assert!(
        relink_to(&mut conn, key, alice, "rhea", relink, 30)
            .await
            .is_err(),
        "refused: the act's disable was reversed"
    );
    drop(conn);
    drop_db(&db).await;
}

/// data-11: a re-link act a later one superseded moves the key no more. After
/// a re-link back, citing the first act again is refused; only the undo of
/// that re-link back, in the commit of its declined enable, cites it.
#[tokio::test]
async fn the_link_guard_refuses_a_superseded_relink_act_except_for_a_declined_enables_undo() {
    let db = db_name("guard_superseded");
    if !mint_database(&db).await {
        return;
    }
    let (mut conn, tenant, roots, key) = guarded(&db).await;
    let [(rhea, _), (alice, _), _] = roots;
    let (first, back, enable) = (
        Uuid::from_u128(0xAF1),
        Uuid::from_u128(0xAF2),
        Uuid::from_u128(0xAF3),
    );
    act_row(
        &mut conn,
        tenant,
        first,
        "relink_keys",
        "effective",
        serde_json::json!({ "person": "rhea", "successor": "alice",
                            "linked": [key.to_string()] }),
        10,
    )
    .await;
    relink_to(&mut conn, key, alice, "rhea", first, 11)
        .await
        .expect("the first re-link");
    act_row(
        &mut conn,
        tenant,
        enable,
        "enable_user",
        "effective",
        serde_json::json!({ "user": "rhea", "relink_back": true }),
        20,
    )
    .await;
    act_row(
        &mut conn,
        tenant,
        back,
        "relink_keys",
        "confirmed",
        serde_json::json!({ "person": "alice", "successor": "rhea", "back": true,
                            "linked": [key.to_string()],
                            "enable_act_id": enable.to_string() }),
        21,
    )
    .await;
    relink_to(&mut conn, key, rhea, "alice", back, 22)
        .await
        .expect("the re-link back");
    assert!(
        relink_to(&mut conn, key, alice, "rhea", first, 30)
            .await
            .is_err(),
        "refused: the first act was superseded by the re-link back"
    );
    sqlx::query("UPDATE admin_acts SET state = 'declined' WHERE tenant_id = $1 AND id = $2")
        .bind(tenant)
        .bind(enable)
        .execute(&mut conn)
        .await
        .expect("the enable declined");
    relink_to(&mut conn, key, alice, "rhea", first, 31)
        .await
        .expect("the declined enable's undo cites the first act");
    drop(conn);
    drop_db(&db).await;
}
