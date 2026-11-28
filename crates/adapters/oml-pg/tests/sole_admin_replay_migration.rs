//! Migrations 0078 and 0079 (ADR-0097 d10, d11, D29; re-review findings
//! server-new-1 and final-new-1): `sole_admin` and each accepted admin
//! entry's `admin_since` are replayed from the tenant's admin-entry events in
//! journal order, with the folds' own semantics, so a tenant leaves
//! `sole_admin` only where two accepted, undisabled admin persons held
//! entries at the same time. 0079 replays `web.signed_up` as the insert its
//! fold is, and a `web.email_changed` on an entry the replay has not seen as
//! an insert. The events are seeded before 0070 under each tenant's own
//! binding, and the owner role runs 0070 through 0079 with no tenant bound
//! under forced row security, as production migrates.

use std::sync::atomic::Ordering;

use oml_pg::MIGRATOR;
use oml_test_pg::{DB_N, drop_db, mint_database, owner_url, run_tag};
use serde_json::{Value, json};
use sqlx::Connection;
use sqlx::migrate::Migrate;
use sqlx::postgres::PgConnection;
use uuid::Uuid;

/// The migration that adds `sole_admin` and `admin_since`.
const ADMIN_ACTS: i64 = 70;
/// The last migration that replays them from the admin-entry events.
const REPLAY: i64 = 79;

/// The per-tenant counts statement of `scripts/ops/read_only_counts.sql`,
/// the text between its `$counts$` quotes, which the script runs for the
/// tenant `oml.tenant_id` names.
fn counts_statement() -> &'static str {
    const SCRIPT: &str = include_str!("../../../../scripts/ops/read_only_counts.sql");
    SCRIPT
        .split("$counts$")
        .nth(1)
        .expect("the script quotes its counts statement in $counts$")
}

fn db_name(tag: &str) -> String {
    format!(
        "oml_sole_admin_replay_{tag}_{}_{}_{}",
        std::process::id(),
        DB_N.fetch_add(1, Ordering::SeqCst),
        run_tag()
    )
}

async fn bind_tenant(conn: &mut PgConnection, tenant: Option<Uuid>) {
    sqlx::query("SELECT set_config('oml.tenant_id', $1, false)")
        .bind(tenant.map(|t| t.to_string()).unwrap_or_default())
        .execute(&mut *conn)
        .await
        .expect("tenant binding");
}

/// One admin-entry event: its type, the email it names (empty for the
/// per-user events), its payload fields and its time.
struct Ev<'a> {
    event_type: &'a str,
    email: &'a str,
    fields: Value,
    at: &'a str,
}

fn ev<'a>(event_type: &'a str, email: &'a str, fields: Value, at: &'a str) -> Ev<'a> {
    Ev {
        event_type,
        email,
        fields,
        at,
    }
}

/// One `web_emails` row as the folds left it: email, user, admin, pending.
type Row<'a> = (&'a str, &'a str, bool, bool);

/// A tenant whose journal holds `events`, in order, and whose allowlist is
/// `rows`, seeded under the tenant's own binding as the serving role
/// writes them.
async fn seed_tenant(
    conn: &mut PgConnection,
    n: u128,
    events: &[Ev<'_>],
    rows: &[Row<'_>],
) -> Uuid {
    let tenant = Uuid::from_u128(0xA078 + n);
    bind_tenant(conn, Some(tenant)).await;
    sqlx::query("INSERT INTO tenants (id, name) VALUES ($1, $2)")
        .bind(tenant)
        .bind(format!("acme{n}"))
        .execute(&mut *conn)
        .await
        .expect("tenant row");
    // The digest index is deployment wide, so each tenant's addresses
    // carry the tenant's number.
    let address = |email: &str| {
        if email.is_empty() {
            String::new()
        } else {
            format!("t{n}.{email}")
        }
    };
    for (email, user, admin, pending) in rows {
        sqlx::query(
            "INSERT INTO web_emails (tenant_id, email_hash, email, user_name, admin, created_at, \
                                     added_by, pending_since) \
             VALUES ($1, sha256(convert_to($2, 'UTF8')), $2, $3, $4, '2026-01-01T00:00:00Z', $5, \
                     CASE WHEN $6 THEN '2026-01-01T00:00:00Z'::timestamptz END)",
        )
        .bind(tenant)
        .bind(address(email))
        .bind(*user)
        .bind(*admin)
        .bind(Uuid::from_u128(0xC078 + n))
        .bind(*pending)
        .execute(&mut *conn)
        .await
        .unwrap_or_else(|e| panic!("entry {email}: {e}"));
    }
    for (seq, e) in events.iter().enumerate() {
        sqlx::query(
            "INSERT INTO journal (tenant_id, seq, event_id, event_type, prev_hash, principal, at, \
                                  payload, signed_bytes_hash, sig, signed_bytes) \
             VALUES ($1, $2, $3, $4, '\\x00', 'acme/admin', $5::timestamptz, \
                     CASE WHEN $7 = '' THEN $6 ELSE $6 || jsonb_build_object('email_digest', \
                         'sha256:' || encode(sha256(convert_to($7, 'UTF8')), 'hex')) END, \
                     '\\x00', '\\x00', '\\x00')",
        )
        .bind(tenant)
        .bind(i64::try_from(seq).expect("small") + 1)
        .bind(Uuid::from_u128(
            0xE078_0000 + n * 64 + u128::try_from(seq).expect("small"),
        ))
        .bind(e.event_type)
        .bind(e.at)
        .bind(&e.fields)
        .bind(address(e.email))
        .execute(&mut *conn)
        .await
        .unwrap_or_else(|err| panic!("event {}: {err}", e.event_type));
    }
    tenant
}

/// The tenants of the replay's cases, seeded before 0070, migrated by the
/// owner role through 0079, and each tenant's `sole_admin` and admin
/// entries' `admin_since` afterwards.
#[tokio::test]
async fn sole_admin_is_replayed_from_the_admin_entry_events_on_the_owner_role() {
    let db = db_name("rls");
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
    for migration in MIGRATOR.iter().filter(|m| m.version < ADMIN_ACTS) {
        conn.apply(migration).await.expect("the migrations apply");
    }
    let admin =
        |user: &str, pending: bool| json!({ "user": user, "admin": true, "pending": pending });
    let a = "alice@example.com";
    let b = "bob@example.com";

    // A pending admin invitation of an existing person, never accepted.
    let pending_never_accepted = seed_tenant(
        &mut conn,
        0,
        &[
            ev(
                "web.email_allowed",
                a,
                admin("alice", false),
                "2026-02-01T10:00:00Z",
            ),
            ev(
                "web.email_allowed",
                b,
                admin("bob", true),
                "2026-02-02T10:00:00Z",
            ),
        ],
        &[(a, "alice", true, false), (b, "bob", true, true)],
    )
    .await;
    // An admin entry moved from eugene to alice with its flag kept.
    let renamed = seed_tenant(
        &mut conn,
        1,
        &[
            ev(
                "web.email_allowed",
                a,
                admin("eugene", false),
                "2026-02-01T10:00:00Z",
            ),
            ev(
                "web.email_changed",
                a,
                admin("alice", false),
                "2026-02-05T10:00:00Z",
            ),
        ],
        &[(a, "alice", true, false)],
    )
    .await;
    // Admin bob left before admin alice was flagged.
    let serial = seed_tenant(
        &mut conn,
        2,
        &[
            ev(
                "web.email_allowed",
                b,
                admin("bob", false),
                "2026-02-01T10:00:00Z",
            ),
            ev(
                "web.email_removed",
                b,
                json!({ "user": "bob", "admin": true, "pending": false }),
                "2026-02-03T10:00:00Z",
            ),
            ev(
                "web.email_allowed",
                a,
                admin("alice", false),
                "2026-02-04T10:00:00Z",
            ),
        ],
        &[(a, "alice", true, false)],
    )
    .await;
    // An unchanged admin entry re-sent later keeps the time it was flagged.
    let resent = seed_tenant(
        &mut conn,
        3,
        &[
            ev(
                "web.email_allowed",
                a,
                admin("alice", false),
                "2026-02-01T10:00:00Z",
            ),
            ev(
                "web.email_changed",
                a,
                admin("alice", false),
                "2026-02-09T10:00:00Z",
            ),
        ],
        &[(a, "alice", true, false)],
    )
    .await;
    // A disabled admin person, and a second one flagged while disabled.
    let disabled = seed_tenant(
        &mut conn,
        4,
        &[
            ev(
                "web.email_allowed",
                b,
                admin("bob", false),
                "2026-02-01T10:00:00Z",
            ),
            ev(
                "web.user_disabled",
                "",
                json!({ "user": "bob" }),
                "2026-02-02T10:00:00Z",
            ),
            ev(
                "web.email_allowed",
                a,
                admin("alice", false),
                "2026-02-03T10:00:00Z",
            ),
        ],
        &[(a, "alice", true, false), (b, "bob", true, false)],
    )
    .await;
    // Two admin persons accepted at the same time; the second one accepts a
    // pending invitation.
    let concurrent = seed_tenant(
        &mut conn,
        5,
        &[
            ev(
                "web.email_allowed",
                a,
                admin("alice", false),
                "2026-02-01T10:00:00Z",
            ),
            ev(
                "web.email_allowed",
                b,
                admin("bob", true),
                "2026-02-02T10:00:00Z",
            ),
            ev(
                "web.email_accepted",
                b,
                json!({ "user": "bob", "admin": true }),
                "2026-02-03T10:00:00Z",
            ),
        ],
        &[(a, "alice", true, false), (b, "bob", true, false)],
    )
    .await;
    // The same pair, the second one later removed: the tenant stays out.
    let left_after = seed_tenant(
        &mut conn,
        6,
        &[
            ev(
                "web.email_allowed",
                a,
                admin("alice", false),
                "2026-02-01T10:00:00Z",
            ),
            ev(
                "web.email_allowed",
                b,
                admin("bob", false),
                "2026-02-02T10:00:00Z",
            ),
            ev(
                "web.email_removed",
                b,
                json!({ "user": "bob", "admin": true, "pending": false }),
                "2026-02-03T10:00:00Z",
            ),
        ],
        &[(a, "alice", true, false)],
    )
    .await;

    // A self-signed-up person whose entry an admin later flagged: the
    // change names an entry only web.signed_up inserted (final-new-1).
    let c = "carol@example.com";
    let signed_up_promoted = seed_tenant(
        &mut conn,
        7,
        &[
            ev(
                "web.signed_up",
                c,
                json!({ "user": "carol", "admin": false, "self_signup": true }),
                "2026-02-01T10:00:00Z",
            ),
            ev(
                "web.email_allowed",
                a,
                admin("alice", false),
                "2026-02-02T10:00:00Z",
            ),
            ev(
                "web.email_changed",
                c,
                admin("carol", false),
                "2026-02-03T10:00:00Z",
            ),
        ],
        &[(a, "alice", true, false), (c, "carol", true, false)],
    )
    .await;
    // A self-signed-up person never flagged: one admin person.
    let signed_up_only = seed_tenant(
        &mut conn,
        8,
        &[
            ev(
                "web.signed_up",
                c,
                json!({ "user": "carol", "admin": false, "self_signup": true }),
                "2026-02-01T10:00:00Z",
            ),
            ev(
                "web.email_allowed",
                a,
                admin("alice", false),
                "2026-02-02T10:00:00Z",
            ),
        ],
        &[(a, "alice", true, false), (c, "carol", false, false)],
    )
    .await;
    // A change to an entry no earlier event names: an unknown history is
    // counted, not skipped.
    let unseen_change = seed_tenant(
        &mut conn,
        9,
        &[
            ev(
                "web.email_allowed",
                a,
                admin("alice", false),
                "2026-02-01T10:00:00Z",
            ),
            ev(
                "web.email_changed",
                b,
                admin("bob", false),
                "2026-02-04T10:00:00Z",
            ),
        ],
        &[(a, "alice", true, false), (b, "bob", true, false)],
    )
    .await;

    bind_tenant(&mut conn, None).await;
    let forced: bool =
        sqlx::query_scalar("SELECT relforcerowsecurity FROM pg_class WHERE relname = 'web_emails'")
            .fetch_one(&mut conn)
            .await
            .expect("the table");
    assert!(forced, "web_emails forces row security for the owner");
    for migration in MIGRATOR
        .iter()
        .filter(|m| (ADMIN_ACTS..=REPLAY).contains(&m.version))
    {
        conn.apply(migration)
            .await
            .unwrap_or_else(|e| panic!("migration {}: {e}", migration.version));
    }

    for (case, tenant, sole, entries) in [
        (
            "pending never accepted",
            pending_never_accepted,
            true,
            vec![("alice", Some("2026-02-01 10:00:00+00")), ("bob", None)],
        ),
        (
            "renamed",
            renamed,
            true,
            vec![("alice", Some("2026-02-05 10:00:00+00"))],
        ),
        (
            "serial",
            serial,
            true,
            vec![("alice", Some("2026-02-04 10:00:00+00"))],
        ),
        (
            "resent",
            resent,
            true,
            vec![("alice", Some("2026-02-01 10:00:00+00"))],
        ),
        (
            "disabled",
            disabled,
            true,
            vec![
                ("alice", Some("2026-02-03 10:00:00+00")),
                ("bob", Some("2026-02-01 10:00:00+00")),
            ],
        ),
        (
            "concurrent",
            concurrent,
            false,
            vec![
                ("alice", Some("2026-02-01 10:00:00+00")),
                ("bob", Some("2026-02-03 10:00:00+00")),
            ],
        ),
        (
            "left after",
            left_after,
            false,
            vec![("alice", Some("2026-02-01 10:00:00+00"))],
        ),
        (
            "signed up, then promoted",
            signed_up_promoted,
            false,
            vec![
                ("alice", Some("2026-02-02 10:00:00+00")),
                ("carol", Some("2026-02-03 10:00:00+00")),
            ],
        ),
        (
            "signed up only",
            signed_up_only,
            true,
            vec![("alice", Some("2026-02-02 10:00:00+00")), ("carol", None)],
        ),
        (
            "unseen change",
            unseen_change,
            false,
            vec![
                ("alice", Some("2026-02-01 10:00:00+00")),
                ("bob", Some("2026-02-04 10:00:00+00")),
            ],
        ),
    ] {
        bind_tenant(&mut conn, Some(tenant)).await;
        let sole_admin: bool = sqlx::query_scalar("SELECT sole_admin FROM tenants WHERE id = $1")
            .bind(tenant)
            .fetch_one(&mut conn)
            .await
            .expect("the tenant");
        assert_eq!(sole_admin, sole, "{case}: sole_admin");
        // The production counts script's replay reads the same, before the
        // upgrade as after it, since it reads only the journal.
        let counts: Vec<(String, String, i64)> = sqlx::query_as(counts_statement())
            .fetch_all(&mut conn)
            .await
            .unwrap_or_else(|e| panic!("{case}: the counts statement: {e}"));
        let after: Vec<i64> = counts
            .iter()
            .filter(|(count, _, _)| count == "sole_admin_after_upgrade")
            .map(|(_, _, value)| *value)
            .collect();
        assert_eq!(
            after,
            vec![i64::from(sole)],
            "{case}: sole_admin_after_upgrade"
        );
        for (user, at) in entries {
            let since: Option<String> = sqlx::query_scalar(
                "SELECT to_char(admin_since AT TIME ZONE 'UTC', 'YYYY-MM-DD HH24:MI:SS') || '+00' \
                   FROM web_emails WHERE tenant_id = $1 AND user_name = $2",
            )
            .bind(tenant)
            .bind(user)
            .fetch_one(&mut conn)
            .await
            .expect("the entry");
            assert_eq!(since.as_deref(), at, "{case}: {user}'s admin_since");
        }
    }
    assert!(
        MIGRATOR.iter().any(|m| m.version == REPLAY),
        "migration 0079 exists"
    );
    conn.close().await.expect("close");
    drop_db(&db).await;
}
