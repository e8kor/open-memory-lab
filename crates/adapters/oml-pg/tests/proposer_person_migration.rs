//! Migration 0100 (#603; ADR-0097, note of 2026-12-08, E6, E7): a ladder
//! move, a claim edge and a brief edge written before it record the person
//! their proposing key counts as when the migration runs, walked as
//! `counted_person_of` walks it, and, where that key was re-linked after the
//! proposal, the person it was re-linked from. Its production owner applies
//! it under forced row security with no tenant named, one tenant at a time.

use std::sync::atomic::Ordering;

use oml_pg::MIGRATOR;
use oml_test_pg::{DB_N, drop_db, mint_database, owner_url, run_tag};
use sqlx::migrate::Migrate;
use sqlx::postgres::PgConnection;
use sqlx::{Connection, Executor};
use uuid::Uuid;

/// The migration that records the proposer's person.
const PROPOSER_PERSON: i64 = 100;

fn db_name(tag: &str) -> String {
    format!(
        "oml_proposer_person_{tag}_{}_{}_{}",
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

async fn run(conn: &mut PgConnection, sql: &str, binds: &[Uuid]) {
    let mut q = sqlx::query(sql);
    for b in binds {
        q = q.bind(*b);
    }
    q.execute(&mut *conn)
        .await
        .unwrap_or_else(|e| panic!("{sql}: {e}"));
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

/// The ids one tenant's fixture names.
struct World {
    tenant: Uuid,
    roots: [(Uuid, &'static str); 3],
    shared: Vec<Uuid>,
    n: u128,
}

impl World {
    fn new(tenant: Uuid) -> Self {
        let id = |k: u128| Uuid::from_u128(tenant.as_u128() * 0x1000 + k);
        Self {
            tenant,
            roots: [(id(1), "rhea"), (id(2), "alice"), (id(3), "sam")],
            shared: (0..10).map(|k| id(0x10 + k)).collect(),
            n: tenant.as_u128() * 0x1000 + 0x100,
        }
    }

    fn next(&mut self) -> Uuid {
        self.n += 1;
        Uuid::from_u128(self.n)
    }

    fn root(&self, name: &str) -> Uuid {
        self.roots
            .iter()
            .find(|(_, n)| *n == name)
            .expect("a root")
            .0
    }

    async fn seed(&self, conn: &mut PgConnection, name: &str) {
        as_tenant(conn, Some(self.tenant)).await;
        sqlx::query("INSERT INTO tenants (id, name) VALUES ($1, $2)")
            .bind(self.tenant)
            .bind(name)
            .execute(&mut *conn)
            .await
            .expect("tenant row");
        partition_for(conn, self.tenant).await;
        let universe = Uuid::from_u128(self.tenant.as_u128() * 0x1000);
        sqlx::query(
            "INSERT INTO workspaces (id, tenant_id, parent_id, name, status, user_root) \
             VALUES ($1, $2, NULL, 'universe', 'protected', false)",
        )
        .bind(universe)
        .bind(self.tenant)
        .execute(&mut *conn)
        .await
        .expect("universe");
        for (id, name) in self.roots {
            sqlx::query(
                "INSERT INTO workspaces (id, tenant_id, parent_id, name, status, user_root) \
                 VALUES ($1, $2, $3, $4, 'development', true)",
            )
            .bind(id)
            .bind(self.tenant)
            .bind(universe)
            .bind(name)
            .execute(&mut *conn)
            .await
            .unwrap_or_else(|e| panic!("root {name}: {e}"));
        }
        for (k, id) in self.shared.iter().enumerate() {
            sqlx::query(
                "INSERT INTO workspaces (id, tenant_id, parent_id, name, status, user_root) \
                 VALUES ($1, $2, $3, $4, 'development', false)",
            )
            .bind(*id)
            .bind(self.tenant)
            .bind(universe)
            .bind(format!("crew-{k}"))
            .execute(&mut *conn)
            .await
            .unwrap_or_else(|e| panic!("crew-{k}: {e}"));
        }
    }

    /// A key row: a session key for `session_for`, or a bearer key in
    /// `user_root` issued by `issued_by` at `issued_seq`.
    async fn key(
        &mut self,
        conn: &mut PgConnection,
        session_for: Option<&str>,
        user_root: Option<Uuid>,
        issued_by: Option<Uuid>,
        issued_seq: i64,
    ) -> Uuid {
        let id = self.next();
        sqlx::query(
            "INSERT INTO api_keys (id, tenant_id, name, role, principal, issued_seq, credential, \
                                   used_by, user_root_id, session_for, issued_by) \
             VALUES ($1, $2, $3, 'reviewer', $3, $4, $5, 'person', $6, $7, $8)",
        )
        .bind(id)
        .bind(self.tenant)
        .bind(format!("key-{}", id.simple()))
        .bind(issued_seq)
        .bind(if session_for.is_some() {
            "session"
        } else {
            "bearer"
        })
        .bind(user_root)
        .bind(session_for)
        .bind(issued_by)
        .execute(&mut *conn)
        .await
        .unwrap_or_else(|e| panic!("key {id}: {e}"));
        id
    }

    /// Links `key` to `user`'s root as the link guard admits it: pending,
    /// then accepted.
    async fn link(&self, conn: &mut PgConnection, key: Uuid, user: &str) {
        let root = self.root(user);
        run(
            conn,
            "UPDATE api_keys SET link_pending_user_id = $2 WHERE id = $1",
            &[key, root],
        )
        .await;
        run(
            conn,
            "UPDATE api_keys SET linked_user_id = $2, link_pending_user_id = NULL WHERE id = $1",
            &[key, root],
        )
        .await;
    }

    /// Re-links `key` from `from` to `to` at `seq`, named by a
    /// `relink_keys` act, as migration 0098's guard admits it.
    async fn relink(&mut self, conn: &mut PgConnection, key: Uuid, from: &str, to: &str, seq: i64) {
        let act = self.next();
        sqlx::query(
            "INSERT INTO admin_acts (tenant_id, id, act, class, target, actor_key_id, state, \
                                     sole_admin, created_at, seq) \
             VALUES ($1, $2, 'relink_keys', 'consent', \
                     jsonb_build_object('person', $5::text, 'successor', $6::text, \
                                        'linked', jsonb_build_array($3::text)), $3, \
                     'effective', false, now(), $4)",
        )
        .bind(self.tenant)
        .bind(act)
        .bind(key)
        .bind(seq)
        .bind(from)
        .bind(to)
        .execute(&mut *conn)
        .await
        .expect("the relink act");
        sqlx::query(
            "UPDATE api_keys SET linked_user_id = $2, relinked_seq = $3, relinked_from = $4, \
                                 relinked_act_id = $5 WHERE id = $1",
        )
        .bind(key)
        .bind(self.root(to))
        .bind(seq)
        .bind(from)
        .bind(act)
        .execute(&mut *conn)
        .await
        .expect("the relink");
    }

    /// A pending ladder move by `key` on the next shared workspace,
    /// proposed at `seq`.
    async fn transition(&mut self, conn: &mut PgConnection, key: Uuid, seq: i64) -> Uuid {
        let id = self.next();
        let workspace = self.shared[usize::try_from(id.as_u128() % 10).expect("small")];
        sqlx::query(
            "INSERT INTO workspace_transitions (id, tenant_id, workspace_id, from_status, \
                 to_status, state, proposer_key_id, proposer_principal, ratifier_key_id, \
                 proposed_seq) \
             VALUES ($1, $2, $3, 'development', 'protected', 'pending', $4, \
                     (SELECT principal FROM api_keys WHERE id = $4), NULL, $5)",
        )
        .bind(id)
        .bind(self.tenant)
        .bind(workspace)
        .bind(key)
        .bind(seq)
        .execute(&mut *conn)
        .await
        .unwrap_or_else(|e| panic!("transition {id}: {e}"));
        id
    }

    /// A journal row of `event_type` at `seq` with `payload`.
    async fn event(
        &mut self,
        conn: &mut PgConnection,
        seq: i64,
        event_type: &str,
        payload: serde_json::Value,
    ) -> Uuid {
        let id = self.next();
        sqlx::query(
            "INSERT INTO journal (tenant_id, seq, event_id, event_type, prev_hash, principal, \
                                  payload, signed_bytes_hash, sig, signed_bytes) \
             VALUES ($1, $2, $3, $4, '\\x00', 'acme/agent', $5, '\\x00', '\\x00', '\\x00')",
        )
        .bind(self.tenant)
        .bind(seq)
        .bind(id)
        .bind(event_type)
        .bind(payload)
        .execute(&mut *conn)
        .await
        .unwrap_or_else(|e| panic!("journal {seq}: {e}"));
        id
    }

    /// A held version in the first shared workspace, written at `seq`.
    async fn memory(&mut self, conn: &mut PgConnection, author: Uuid, seq: i64) -> Uuid {
        let event = self
            .event(conn, seq, "submission.remember", serde_json::json!({}))
            .await;
        let id = self.next();
        sqlx::query(
            "INSERT INTO memories (id, tenant_id, workspace_id, claim, claim_digest, status, \
                                   created_event_id, claim_key, author_principal, author_key_id, \
                                   version, kind, body_bytes) \
             VALUES ($1, $2, $3, 'a held note', '\\x00', 'held', $4, $5, 'acme/agent', $6, \
                     1, 'memory', 11)",
        )
        .bind(id)
        .bind(self.tenant)
        .bind(self.shared[0])
        .bind(event)
        .bind(format!("note-{}", id.simple()))
        .bind(author)
        .execute(&mut *conn)
        .await
        .unwrap_or_else(|e| panic!("memory {id}: {e}"));
        id
    }
}

async fn person_of(conn: &mut PgConnection, table: &str, id: Uuid) -> Option<String> {
    sqlx::query_scalar(&format!(
        "SELECT proposer_person::text FROM {table} WHERE id = $1"
    ))
    .bind(id)
    .fetch_one(&mut *conn)
    .await
    .unwrap_or_else(|e| panic!("{table} {id}: {e}"))
}

/// Rows seeded before 0100 take the person their proposing key counts as
/// when it runs: a session key's person, a linked key's, a user key's
/// through the linked key that issued it; the person a key was re-linked
/// from where the re-link came after the proposal; no person for an
/// unlinked tenant key and for a user key issued through a key re-linked
/// before the proposal. Each tenant's rows are filled under its own row
/// security, the owner applying 0100 with no tenant named.
#[tokio::test]
async fn migration_0100_fills_the_proposer_person_of_rows_written_before_it() {
    let db = db_name("backfill");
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
    for migration in MIGRATOR.iter().filter(|m| m.version < PROPOSER_PERSON) {
        conn.apply(migration).await.expect("the migrations apply");
    }

    let mut acme = World::new(Uuid::from_u128(0xA100));
    acme.seed(&mut conn, "acme").await;
    let session = acme.key(&mut conn, Some("sam"), None, None, 1).await;
    let rheas = acme.key(&mut conn, None, None, None, 2).await;
    acme.link(&mut conn, rheas, "rhea").await;
    let moved = acme.key(&mut conn, None, None, None, 3).await;
    acme.link(&mut conn, moved, "rhea").await;
    let agent = acme.key(&mut conn, None, None, None, 4).await;
    let through = acme
        .key(&mut conn, None, Some(acme.root("sam")), Some(rheas), 5)
        .await;
    let under_moved = acme
        .key(&mut conn, None, Some(acme.root("sam")), Some(moved), 30)
        .await;
    acme.relink(&mut conn, moved, "rhea", "alice", 50).await;

    // (table, row, the person 0100 records)
    let mut expected: Vec<(&str, Uuid, Option<&str>)> = Vec::new();
    for (key, seq, person) in [
        (session, 10, Some("sam")),
        (rheas, 11, Some("rhea")),
        (moved, 40, Some("rhea")),
        (moved, 60, Some("alice")),
        (through, 12, Some("rhea")),
        (under_moved, 45, Some("rhea")),
        (under_moved, 70, None),
        (agent, 13, None),
    ] {
        let id = acme.transition(&mut conn, key, seq).await;
        expected.push(("workspace_transitions", id, person));
    }
    let note = acme.memory(&mut conn, agent, 20).await;
    let other = acme.memory(&mut conn, agent, 21).await;
    for (key, seq, person) in [(moved, 42, Some("rhea")), (session, 43, Some("sam"))] {
        let edge = acme.next();
        acme.event(
            &mut conn,
            seq,
            "brief_edge.proposed",
            serde_json::json!({ "edge_id": edge.to_string() }),
        )
        .await;
        sqlx::query(
            "INSERT INTO brief_edges (id, tenant_id, artifact_id, workspace_id, state, \
                                      proposer_key_id, created_at) \
             VALUES ($1, $2, $3, $4, 'pending', $5, now())",
        )
        .bind(edge)
        .bind(acme.tenant)
        .bind(note)
        .bind(acme.shared[1])
        .bind(key)
        .execute(&mut conn)
        .await
        .expect("a brief edge");
        expected.push(("brief_edges", edge, person));
    }
    for (key, seq, person) in [(moved, 61, Some("alice")), (rheas, 62, Some("rhea"))] {
        let edge = acme.next();
        acme.event(
            &mut conn,
            seq,
            "claim_edge.proposed",
            serde_json::json!({ "edge_id": edge.to_string() }),
        )
        .await;
        sqlx::query(
            "INSERT INTO claim_edges (id, tenant_id, src_artifact_id, dst_artifact_id, label, \
                                      state, proposer_key_id, created_at) \
             VALUES ($1, $2, $3, $4, 'acme:supports', 'pending', $5, now())",
        )
        .bind(edge)
        .bind(acme.tenant)
        .bind(note)
        .bind(other)
        .bind(key)
        .execute(&mut conn)
        .await
        .expect("a claim edge");
        expected.push(("claim_edges", edge, person));
    }

    let mut globex = World::new(Uuid::from_u128(0xB100));
    globex.seed(&mut conn, "globex").await;
    let zed = globex.key(&mut conn, Some("zed"), None, None, 1).await;
    let globex_move = globex.transition(&mut conn, zed, 10).await;

    // The owner applies 0100 with no tenant named.
    as_tenant(&mut conn, None).await;
    let migration = MIGRATOR
        .iter()
        .find(|m| m.version == PROPOSER_PERSON)
        .expect("migration 0100");
    conn.apply(migration).await.expect("0100 applies");

    as_tenant(&mut conn, Some(acme.tenant)).await;
    for (table, id, person) in &expected {
        assert_eq!(
            person_of(&mut conn, table, *id).await.as_deref(),
            *person,
            "{table} {id}"
        );
    }
    as_tenant(&mut conn, Some(globex.tenant)).await;
    assert_eq!(
        person_of(&mut conn, "workspace_transitions", globex_move)
            .await
            .as_deref(),
        Some("zed"),
        "each tenant is filled under its own row security"
    );

    // Run again, it writes what it wrote once.
    sqlx::query("DELETE FROM _sqlx_migrations WHERE version = $1")
        .bind(PROPOSER_PERSON)
        .execute(&mut conn)
        .await
        .expect("forget 0100");
    as_tenant(&mut conn, None).await;
    conn.apply(migration).await.expect("0100 applies again");
    as_tenant(&mut conn, Some(acme.tenant)).await;
    for (table, id, person) in &expected {
        assert_eq!(
            person_of(&mut conn, table, *id).await.as_deref(),
            *person,
            "{table} {id}, again"
        );
    }
    drop(conn);
    drop_db(&db).await;
}

/// An owner connection to `db` with every migration before 0100 applied.
async fn before_0100(db: &str) -> PgConnection {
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
    for migration in MIGRATOR.iter().filter(|m| m.version < PROPOSER_PERSON) {
        conn.apply(migration).await.expect("the migrations apply");
    }
    conn
}

/// Applies 0100 as its owner, with no tenant named.
async fn apply_0100(conn: &mut PgConnection) {
    as_tenant(conn, None).await;
    let migration = MIGRATOR
        .iter()
        .find(|m| m.version == PROPOSER_PERSON)
        .expect("migration 0100");
    conn.apply(migration).await.expect("0100 applies");
}

/// data-6: 0100's walk counts the cases where it and `counted_person_of`
/// could part as `counted_person_of` counts them (`COUNTED_PERSON_DEPTH`
/// 32, `app.rs`): a user key 31 steps below a linked key counts as its
/// person, one 32 or 33 steps below as no person; a user key with no issuer
/// and one whose issuer the tenant does not hold count as no person; and a
/// user key issued through a key inside the window a reversed re-link held
/// it counts as no person, while one issued before or after that window
/// counts as the key's person (S1(c), S11).
#[tokio::test]
async fn migration_0100_counts_the_walks_edge_cases_as_counted_person_of_does() {
    let db = db_name("edges");
    if !mint_database(&db).await {
        return;
    }
    let mut conn = before_0100(&db).await;
    let mut acme = World::new(Uuid::from_u128(0xA101));
    acme.seed(&mut conn, "acme").await;
    let sam = acme.root("sam");
    let rheas = acme.key(&mut conn, None, None, None, 2).await;
    acme.link(&mut conn, rheas, "rhea").await;
    // A chain of user keys under rhea's linked key, 33 deep.
    let mut chain = Vec::new();
    let mut issuer = rheas;
    for step in 0..33_i64 {
        issuer = acme
            .key(&mut conn, None, Some(sam), Some(issuer), 3 + step)
            .await;
        chain.push(issuer);
    }
    let orphan = acme.key(&mut conn, None, Some(sam), None, 40).await;
    let dangling = acme
        .key(
            &mut conn,
            None,
            Some(sam),
            Some(Uuid::from_u128(0xDEAD)),
            41,
        )
        .await;
    let returned = acme.key(&mut conn, None, None, None, 42).await;
    acme.link(&mut conn, returned, "rhea").await;
    run(
        &mut conn,
        "UPDATE api_keys SET relink_window_from = 50, relink_window_until = 60 WHERE id = $1",
        &[returned],
    )
    .await;
    let early = acme
        .key(&mut conn, None, Some(sam), Some(returned), 45)
        .await;
    let inside = acme
        .key(&mut conn, None, Some(sam), Some(returned), 55)
        .await;
    let late = acme
        .key(&mut conn, None, Some(sam), Some(returned), 65)
        .await;
    let mut expected: Vec<(Uuid, Option<&str>, &str)> = Vec::new();
    for (key, person, why) in [
        (chain[30], Some("rhea"), "31 steps below the linked key"),
        (chain[31], None, "32 steps below"),
        (chain[32], None, "33 steps below"),
        (orphan, None, "no issuer"),
        (dangling, None, "an issuer the tenant does not hold"),
        (early, Some("rhea"), "issued before the window"),
        (inside, None, "issued inside the window"),
        (late, Some("rhea"), "issued after the window"),
    ] {
        let id = acme.transition(&mut conn, key, 100).await;
        expected.push((id, person, why));
    }
    apply_0100(&mut conn).await;
    as_tenant(&mut conn, Some(acme.tenant)).await;
    for (id, person, why) in &expected {
        assert_eq!(
            person_of(&mut conn, "workspace_transitions", *id)
                .await
                .as_deref(),
            *person,
            "{why}"
        );
    }
    drop(conn);
    drop_db(&db).await;
}

/// data-4 and data-10: a rebuild restores the proposer person 0100 filled
/// from what 0100 recorded, not from the links as of the cut: a key unlinked
/// after the upgrade keeps its row's person, and a row proposed after 0100
/// with no person stays without one though its key is linked later (ADR-0090
/// d4).
#[tokio::test]
async fn a_rebuild_restores_the_backfilled_persons_from_0100s_record_not_from_links_at_the_cut() {
    let db = db_name("twin");
    if !mint_database(&db).await {
        return;
    }
    let mut conn = before_0100(&db).await;
    let mut acme = World::new(Uuid::from_u128(0xA102));
    acme.seed(&mut conn, "acme").await;
    let session = acme.key(&mut conn, Some("sam"), None, None, 1).await;
    let rheas = acme.key(&mut conn, None, None, None, 2).await;
    acme.link(&mut conn, rheas, "rhea").await;
    let agent = acme.key(&mut conn, None, None, None, 3).await;
    let mut before = Vec::new();
    for (key, seq) in [(session, 10), (rheas, 11), (agent, 12)] {
        before.push(acme.transition(&mut conn, key, seq).await);
    }
    apply_0100(&mut conn).await;
    as_tenant(&mut conn, Some(acme.tenant)).await;
    let mut live = Vec::new();
    for id in &before {
        live.push(person_of(&mut conn, "workspace_transitions", *id).await);
    }
    assert_eq!(live[1].as_deref(), Some("rhea"));
    // After the upgrade: rhea's key is unlinked, the agent key proposes with
    // no person and is linked to sam afterwards.
    run(
        &mut conn,
        "UPDATE api_keys SET linked_user_id = NULL WHERE id = $1",
        &[rheas],
    )
    .await;
    let after = acme.transition(&mut conn, agent, 200).await;
    acme.link(&mut conn, agent, "sam").await;
    // The rebuild's replay leaves every row as its event carries it: NULL.
    sqlx::query("UPDATE workspace_transitions SET proposer_person = NULL WHERE tenant_id = $1")
        .bind(acme.tenant)
        .execute(&mut conn)
        .await
        .expect("as the replay leaves them");
    let restored: i64 = sqlx::query_scalar("SELECT oml_restore_proposer_persons()")
        .fetch_one(&mut conn)
        .await
        .expect("the rebuild's restore");
    assert_eq!(restored, 2, "the two rows 0100 filled with a person");
    let mut rebuilt = Vec::new();
    for id in &before {
        rebuilt.push(person_of(&mut conn, "workspace_transitions", *id).await);
    }
    assert_eq!(rebuilt, live, "the twin's rows equal the live rows");
    assert_eq!(
        person_of(&mut conn, "workspace_transitions", after).await,
        None,
        "a row proposed after 0100 is not filled"
    );
    drop(conn);
    drop_db(&db).await;
}
