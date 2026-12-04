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

/// One tenant seeded before 0095: its row, partitions, a `universe` root,
/// a crew, and four keys: `0xC951` a contributor (the author), `0xC952` a
/// person's reviewer key, `0xC953` a `used_by: person` reviewer key with a
/// crew and `0xC954` an agent's reviewer key. Answers the root's id; the
/// connection is left bound to the tenant.
async fn seed_tenant(conn: &mut PgConnection, tenant: Uuid) -> Uuid {
    sqlx::query("SELECT set_config('oml.tenant_id', $1::text, false)")
        .bind(tenant)
        .execute(&mut *conn)
        .await
        .expect("tenant");
    sqlx::query("INSERT INTO tenants (id, name) VALUES ($1, 'acme')")
        .bind(tenant)
        .execute(&mut *conn)
        .await
        .expect("tenant row");
    partition_for(conn, tenant).await;
    let universe = Uuid::from_u128(tenant.as_u128() ^ 0x1000);
    sqlx::query(
        "INSERT INTO workspaces (id, tenant_id, parent_id, name, status) \
         VALUES ($1, $2, NULL, 'universe', 'protected')",
    )
    .bind(universe)
    .bind(tenant)
    .execute(&mut *conn)
    .await
    .expect("universe");
    let crew = Uuid::from_u128(tenant.as_u128() ^ 0x2000);
    sqlx::query("INSERT INTO crews (id, tenant_id, created_at) VALUES ($1, $2, now())")
        .bind(crew)
        .bind(tenant)
        .execute(&mut *conn)
        .await
        .expect("crew");
    // (key, role, used_by, crew)
    let keys: [(u128, &str, &str, Option<Uuid>); 4] = [
        (0xC951, "contributor", "agent", None),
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
        .execute(&mut *conn)
        .await
        .unwrap_or_else(|e| panic!("key {n}: {e}"));
    }
    universe
}

/// The seeded tenant's journal, appended to with no signature: 0095 reads
/// payloads and keys only.
struct Journal {
    tenant: Uuid,
    seq: i64,
}

impl Journal {
    async fn append(
        &mut self,
        conn: &mut PgConnection,
        event_type: &str,
        key: Option<Uuid>,
        payload: String,
    ) -> Uuid {
        self.seq += 1;
        let event = Uuid::from_u128(0xE095_0000 + u128::try_from(self.seq).expect("small"));
        sqlx::query(
            "INSERT INTO journal (tenant_id, seq, event_id, event_type, prev_hash, principal, \
                                  payload, signed_bytes_hash, sig, signed_bytes, api_key_id) \
             VALUES ($1, $2, $3, $4, '\\x00', 'acme', $5::jsonb, '\\x00', '\\x00', '\\x00', $6)",
        )
        .bind(self.tenant)
        .bind(self.seq)
        .bind(event)
        .bind(event_type)
        .bind(payload)
        .bind(key)
        .execute(&mut *conn)
        .await
        .unwrap_or_else(|e| panic!("{event_type}: {e}"));
        event
    }
}

/// A promoted version's row as 0095 finds it; `tip` false for one a later
/// supersession replaced.
async fn promoted_row(
    conn: &mut PgConnection,
    (tenant, universe): (Uuid, Uuid),
    id: Uuid,
    created: Uuid,
    (claim_key, version, tip): (&str, i64, bool),
    approver_used_by: &str,
) {
    sqlx::query(
        "INSERT INTO memories (id, tenant_id, workspace_id, claim, claim_digest, status, \
                               created_event_id, claim_key, author_principal, author_key_id, \
                               version, kind, body_bytes, is_tip, promoted_at, \
                               approver_used_by, approver_same_user, approved_at) \
         VALUES ($1, $2, $3, 'a rule', '\\x00', 'promoted', $4, $5, 'acme', $6, \
                 $7, 'steering', 6, $8, now(), $9, false, now())",
    )
    .bind(id)
    .bind(tenant)
    .bind(universe)
    .bind(created)
    .bind(claim_key)
    .bind(Uuid::from_u128(0xC951))
    .bind(version)
    .bind(tip)
    .bind(approver_used_by)
    .execute(&mut *conn)
    .await
    .unwrap_or_else(|e| panic!("memory {id}: {e}"));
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
    let universe = seed_tenant(&mut conn, tenant).await;
    let author = Uuid::from_u128(0xC951);
    let mut journal = Journal { tenant, seq: 10 };
    // (version, the approving key or none for a fix, approver_used_by, what 0095 records)
    let rows: [(u128, Option<u128>, &str, bool); 4] = [
        (0xD951, Some(0xC952), "person", true),
        (0xD952, Some(0xC953), "person", false),
        (0xD953, Some(0xC954), "agent", false),
        (0xD954, None, "person", true),
    ];
    for (n, (id, approver, used_by, _)) in rows.iter().enumerate() {
        let id = Uuid::from_u128(*id);
        let created = journal
            .append(
                &mut conn,
                "submission.remember",
                Some(author),
                format!(r#"{{"artifact_id": "{id}"}}"#),
            )
            .await;
        promoted_row(
            &mut conn,
            (tenant, universe),
            id,
            created,
            (&format!("rule-{n}"), 1, true),
            used_by,
        )
        .await;
        let verdict = match approver {
            Some(key) => {
                journal
                    .append(
                        &mut conn,
                        "review.approve",
                        Some(Uuid::from_u128(*key)),
                        format!(r#"{{"artifact_id": "{id}", "verdict": "approve"}}"#),
                    )
                    .await
            }
            None => created,
        };
        journal
            .append(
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
    // data-3: the column commits before the backfill reads a row, so the
    // backfill never holds the ADD COLUMN's ACCESS EXCLUSIVE lock on
    // memories (0061's shape).
    let column: String = sqlx::query_scalar(
        "SELECT xmin::text FROM pg_attribute \
          WHERE attrelid = 'memories'::regclass AND attname = 'approver_person'",
    )
    .fetch_one(&mut conn)
    .await
    .expect("the column");
    let filled: String = sqlx::query_scalar(
        "SELECT xmin::text FROM memories WHERE approver_person IS NOT NULL LIMIT 1",
    )
    .fetch_one(&mut conn)
    .await
    .expect("a filled row");
    assert_ne!(filled, column, "the backfill commits apart from the column");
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

/// data-4: 0095 reads a supersession's subject from `new_artifact_id` and
/// a promotion's verdict from v0.1.0's `verdict_event_id` too. A rule
/// approved by a person's reviewer key and then superseded by a version a
/// crew's `used_by: person` key approved keeps its own reading while the
/// successor tip is not a person's; a promotion naming its verdict by
/// `verdict_event_id` resolves to that verdict's key, over the
/// `approver_used_by` fallback.
#[tokio::test]
async fn migration_0095_reads_a_supersessions_successor_and_a_legacy_verdict_event_id() {
    let db = db_name("supersede");
    if !mint_database(&db).await {
        return;
    }
    let mut conn = schema_before(&db, APPROVER_PERSON).await;
    let tenant = Uuid::from_u128(0xA096);
    let universe = seed_tenant(&mut conn, tenant).await;
    let author = Some(Uuid::from_u128(0xC951));
    let mut journal = Journal { tenant, seq: 10 };
    let (v1, v2, legacy) = (
        Uuid::from_u128(0xD961),
        Uuid::from_u128(0xD962),
        Uuid::from_u128(0xD963),
    );

    // v1, approved by a person's reviewer key and promoted.
    let created = journal
        .append(
            &mut conn,
            "submission.remember",
            author,
            format!(r#"{{"artifact_id": "{v1}"}}"#),
        )
        .await;
    promoted_row(
        &mut conn,
        (tenant, universe),
        v1,
        created,
        ("rule", 1, false),
        "person",
    )
    .await;
    let verdict = journal
        .append(
            &mut conn,
            "review.approve",
            Some(Uuid::from_u128(0xC952)),
            format!(r#"{{"artifact_id": "{v1}", "verdict": "approve"}}"#),
        )
        .await;
    journal
        .append(
            &mut conn,
            "lifecycle.promote",
            author,
            format!(r#"{{"artifact_id": "{v1}", "ratification_event_id": "{verdict}"}}"#),
        )
        .await;
    // v2 supersedes it, approved by the crew's used_by: person key.
    let created = journal
        .append(
            &mut conn,
            "submission.remember",
            author,
            format!(r#"{{"artifact_id": "{v2}"}}"#),
        )
        .await;
    promoted_row(
        &mut conn,
        (tenant, universe),
        v2,
        created,
        ("rule", 2, true),
        "person",
    )
    .await;
    let verdict = journal
        .append(
            &mut conn,
            "review.approve",
            Some(Uuid::from_u128(0xC953)),
            format!(r#"{{"artifact_id": "{v2}", "verdict": "approve"}}"#),
        )
        .await;
    journal
        .append(
            &mut conn,
            "lifecycle.supersede",
            author,
            format!(
                r#"{{"new_artifact_id": "{v2}", "new_version": 2, "replaces_artifact_id": "{v1}", "replaces_version": 1, "ratification_event_id": "{verdict}"}}"#
            ),
        )
        .await;
    // A v0.1.0 promotion naming its verdict verdict_event_id, approved by a
    // person's reviewer key though its row's approver_used_by reads agent.
    let created = journal
        .append(
            &mut conn,
            "submission.remember",
            author,
            format!(r#"{{"artifact_id": "{legacy}"}}"#),
        )
        .await;
    promoted_row(
        &mut conn,
        (tenant, universe),
        legacy,
        created,
        ("legacy", 1, true),
        "agent",
    )
    .await;
    let verdict = journal
        .append(
            &mut conn,
            "review.approve",
            Some(Uuid::from_u128(0xC952)),
            format!(r#"{{"artifact_id": "{legacy}", "verdict": "approve"}}"#),
        )
        .await;
    journal
        .append(
            &mut conn,
            "lifecycle.promote",
            author,
            format!(r#"{{"artifact_id": "{legacy}", "verdict_event_id": "{verdict}"}}"#),
        )
        .await;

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
    for (id, person) in [(v1, true), (v2, false), (legacy, true)] {
        let recorded: Option<bool> =
            sqlx::query_scalar("SELECT approver_person FROM memories WHERE id = $1")
                .bind(id)
                .fetch_one(&mut conn)
                .await
                .expect("the version");
        assert_eq!(recorded, Some(person), "version {id}");
    }
    drop(conn);
    drop_db(&db).await;
}
