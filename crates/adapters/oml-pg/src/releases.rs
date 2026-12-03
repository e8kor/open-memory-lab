//! Workspace releases in PostgreSQL (migration 0080; ADR-0085 d1-d4, d9,
//! d13; D3): the four release folds, the re-point fold and the reads the
//! release ports answer. The `latest` resolution walks the node's ancestors
//! in one statement and resolves per node as
//! [`oml_app::domain::release::resolve_latest`] does.

use oml_app::domain::EventTime;
use oml_app::domain::MemoryKind;
use oml_app::domain::name::Name;
use oml_app::domain::release::{
    LatestBy, LatestPointer, ReleaseMember, ReleaseRecord, ReleaseState, resolve_latest,
};
use oml_app::ports::StoreError;
use serde_json::Value;
use sqlx::{Postgres, Row, Transaction};
use uuid::Uuid;

use super::{backend, set_tenant};

/// The key and person an act on a release ran as.
pub(super) struct Actor<'a> {
    pub key_id: Uuid,
    pub person: Option<&'a Name>,
}

/// One `release_members` row as read.
type MemberRow = (Uuid, Uuid, String, i32, String, String, Option<String>);

fn member_from_row(
    (memory_id, workspace_id, claim_key, version, kind, digest, severity): MemberRow,
) -> Result<ReleaseMember, StoreError> {
    Ok(ReleaseMember {
        memory_id,
        workspace_id,
        claim_key,
        version: u32::try_from(version).map_err(backend)?,
        kind: MemoryKind::parse(&kind)
            .ok_or_else(|| StoreError::Backend(format!("member kind {kind}")))?,
        digest,
        severity,
    })
}

const TS: &str = "'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"'";

fn release_columns() -> String {
    let t = |c: &str| format!("to_char({c} AT TIME ZONE 'UTC', {TS})");
    format!(
        "id, workspace_id, state, label, manifest_digest, member_count, breaking, \
         proposer_key_id, proposer_person, {}, proposed_seq, publisher_key_id, \
         publisher_person, {}, published_seq, withdrawn_by_key_id, withdrawn_by_person, {}, \
         withdraw_reason, loosens_guardrail, acknowledged_by_key_id, acknowledged_by_person, {}",
        t("proposed_at"),
        t("published_at"),
        t("withdrawn_at"),
        t("acknowledged_at"),
    )
}

fn time(s: Option<String>) -> Result<Option<EventTime>, StoreError> {
    s.map(|s| EventTime::parse(&s).map_err(backend)).transpose()
}

fn name(s: Option<String>) -> Result<Option<Name>, StoreError> {
    s.map(|s| Name::parse(&s).map_err(backend)).transpose()
}

fn seq(v: Option<i64>) -> Result<Option<u64>, StoreError> {
    v.map(|v| u64::try_from(v).map_err(backend)).transpose()
}

fn release_from_row(
    tenant_id: Uuid,
    row: &sqlx::postgres::PgRow,
) -> Result<ReleaseRecord, StoreError> {
    let state: String = row.try_get(2).map_err(backend)?;
    let breaking: Value = row.try_get(6).map_err(backend)?;
    let member_count: i32 = row.try_get(5).map_err(backend)?;
    let proposed_seq: i64 = row.try_get(10).map_err(backend)?;
    Ok(ReleaseRecord {
        release_id: row.try_get(0).map_err(backend)?,
        tenant_id,
        workspace_id: row.try_get(1).map_err(backend)?,
        state: ReleaseState::parse(&state)
            .ok_or_else(|| StoreError::Backend(format!("release state {state}")))?,
        label: row.try_get(3).map_err(backend)?,
        manifest_digest: row.try_get(4).map_err(backend)?,
        member_count: u32::try_from(member_count).map_err(backend)?,
        breaking: match breaking {
            Value::Array(items) => items,
            _ => Vec::new(),
        },
        proposer_key_id: row.try_get(7).map_err(backend)?,
        proposer_person: name(row.try_get(8).map_err(backend)?)?,
        proposed_at: time(row.try_get(9).map_err(backend)?)?
            .ok_or_else(|| StoreError::Backend("release with no proposed_at".to_owned()))?,
        proposed_seq: u64::try_from(proposed_seq).map_err(backend)?,
        publisher_key_id: row.try_get(11).map_err(backend)?,
        publisher_person: name(row.try_get(12).map_err(backend)?)?,
        published_at: time(row.try_get(13).map_err(backend)?)?,
        published_seq: seq(row.try_get(14).map_err(backend)?)?,
        withdrawn_by_key_id: row.try_get(15).map_err(backend)?,
        withdrawn_by_person: name(row.try_get(16).map_err(backend)?)?,
        withdrawn_at: time(row.try_get(17).map_err(backend)?)?,
        withdraw_reason: row.try_get(18).map_err(backend)?,
        loosens_guardrail: row.try_get(19).map_err(backend)?,
        acknowledged_by_key_id: row.try_get(20).map_err(backend)?,
        acknowledged_by_person: name(row.try_get(21).map_err(backend)?)?,
        acknowledged_at: time(row.try_get(22).map_err(backend)?)?,
    })
}

/// Refuses the commit unless `release_id` is the tenant's and in `wanted`,
/// locking its row; answers its workspace.
async fn locked_in(
    tx: &mut Transaction<'_, Postgres>,
    tenant_id: Uuid,
    release_id: Uuid,
    wanted: ReleaseState,
) -> Result<(Uuid, bool, bool), StoreError> {
    let row: Option<(Uuid, String, bool, bool)> = sqlx::query_as(
        "SELECT workspace_id, state, loosens_guardrail, acknowledged_at IS NOT NULL \
           FROM releases WHERE tenant_id = $1 AND id = $2 FOR UPDATE",
    )
    .bind(tenant_id)
    .bind(release_id)
    .fetch_optional(&mut **tx)
    .await
    .map_err(backend)?;
    let Some((workspace_id, state, loosens, acknowledged)) = row else {
        return Err(StoreError::Backend(format!(
            "release {release_id} is not this tenant's"
        )));
    };
    if state != wanted.as_str() {
        return Err(StoreError::Backend(format!(
            "release {release_id} is {state}, not {}",
            wanted.as_str()
        )));
    }
    Ok((workspace_id, loosens, acknowledged))
}

/// `workspace.release_proposed` (ADR-0085 d1, D3).
pub(super) async fn fold_proposed(
    tx: &mut Transaction<'_, Postgres>,
    tenant_id: Uuid,
    seq: i64,
    at: &EventTime,
    record: &ReleaseRecord,
    members: &[ReleaseMember],
    gates: &[oml_app::domain::release::GateRecord],
) -> Result<(), StoreError> {
    if record.state != ReleaseState::Proposed || record.label.is_some() {
        return Err(StoreError::Backend(format!(
            "release {} is proposed with no label",
            record.release_id
        )));
    }
    if usize::try_from(record.member_count).ok() != Some(members.len()) {
        return Err(StoreError::Backend(format!(
            "release {}'s member count is not its manifest's",
            record.release_id
        )));
    }
    sqlx::query(
        "INSERT INTO releases (tenant_id, id, workspace_id, state, label, manifest_digest, \
         member_count, breaking, proposer_key_id, proposer_person, proposed_at, proposed_seq) \
         VALUES ($1, $2, $3, 'proposed', NULL, $4, $5, $6, $7, $8, $9::timestamptz, $10)",
    )
    .bind(tenant_id)
    .bind(record.release_id)
    .bind(record.workspace_id)
    .bind(&record.manifest_digest)
    .bind(i32::try_from(record.member_count).map_err(backend)?)
    .bind(Value::Array(record.breaking.clone()))
    .bind(record.proposer_key_id)
    .bind(record.proposer_person.as_ref().map(Name::as_str))
    .bind(at.as_str())
    .bind(seq)
    .execute(&mut **tx)
    .await
    .map_err(backend)?;
    for m in members {
        sqlx::query(
            "INSERT INTO release_members (tenant_id, release_id, memory_id, workspace_id, \
             claim_key, version, kind, digest, severity) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)",
        )
        .bind(tenant_id)
        .bind(record.release_id)
        .bind(m.memory_id)
        .bind(m.workspace_id)
        .bind(&m.claim_key)
        .bind(i32::try_from(m.version).map_err(backend)?)
        .bind(m.kind.as_str())
        .bind(&m.digest)
        .bind(m.severity.as_deref())
        .execute(&mut **tx)
        .await
        .map_err(backend)?;
    }
    for g in gates {
        upsert_gate(tx, tenant_id, record.release_id, (at, seq), g).await?;
    }
    Ok(())
}

/// Upserts one gate record of `release_id` (ADR-0086 d6; migrations 0083
/// and 0084): a gate is recorded once, and a later record replaces it.
pub(super) async fn upsert_gate(
    tx: &mut Transaction<'_, Postgres>,
    tenant_id: Uuid,
    release_id: Uuid,
    (at, seq): (&EventTime, i64),
    g: &oml_app::domain::release::GateRecord,
) -> Result<(), StoreError> {
    let overrides: Option<Value> = (!g.overrides.is_empty()).then(|| {
        Value::Array(
            g.overrides
                .iter()
                .map(oml_app::domain::release::GateOverride::to_json)
                .collect(),
        )
    });
    sqlx::query(
        "INSERT INTO release_gates (tenant_id, release_id, gate, manifest_digest, outcome, \
                server_version, override_record, recorded_at, recorded_seq, detail) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8::timestamptz, $9, $10) \
         ON CONFLICT (tenant_id, release_id, gate) DO UPDATE SET \
                manifest_digest = EXCLUDED.manifest_digest, outcome = EXCLUDED.outcome, \
                server_version = EXCLUDED.server_version, \
                override_record = EXCLUDED.override_record, \
                recorded_at = EXCLUDED.recorded_at, recorded_seq = EXCLUDED.recorded_seq, \
                detail = EXCLUDED.detail",
    )
    .bind(tenant_id)
    .bind(release_id)
    .bind(g.gate.as_str())
    .bind(&g.manifest_digest)
    .bind(g.outcome.as_str())
    .bind(&g.server_version)
    .bind(overrides)
    .bind(at.as_str())
    .bind(seq)
    .bind((!g.detail.is_null()).then(|| g.detail.clone()))
    .execute(&mut **tx)
    .await
    .map_err(backend)?;
    Ok(())
}

/// What a publish binds: the label, and the admin re-point it ends (d13).
pub(super) struct Published<'a> {
    pub label: &'a str,
    pub ends_repoint: Option<Uuid>,
    pub gates: &'a [oml_app::domain::release::GateRecord],
}

/// `workspace.release_ratified` (d4, D3, d13).
pub(super) async fn fold_ratified(
    tx: &mut Transaction<'_, Postgres>,
    tenant_id: Uuid,
    seq: i64,
    at: &EventTime,
    release_id: Uuid,
    published: Published<'_>,
    by: Actor<'_>,
) -> Result<(), StoreError> {
    let label = published.label;
    let ends_repoint = published.ends_repoint;
    let (workspace_id, _, _) = locked_in(tx, tenant_id, release_id, ReleaseState::Proposed).await?;
    for g in published.gates {
        upsert_gate(tx, tenant_id, release_id, (at, seq), g).await?;
    }
    sqlx::query(
        "UPDATE releases SET state = 'published', label = $3, publisher_key_id = $4, \
                publisher_person = $5, published_at = $6::timestamptz, published_seq = $7 \
          WHERE tenant_id = $1 AND id = $2",
    )
    .bind(tenant_id)
    .bind(release_id)
    .bind(label)
    .bind(by.key_id)
    .bind(by.person.map(Name::as_str))
    .bind(at.as_str())
    .bind(seq)
    .execute(&mut **tx)
    .await
    .map_err(backend)?;
    // The publish ends the workspace's re-point, and names the fix that set
    // it, or none: a pointer the app did not read before sealing aborts the
    // commit (ADR-0085 d13; lane A's reading of 2026-11-30).
    let ended: Option<Option<Uuid>> = sqlx::query_scalar(
        "DELETE FROM release_pointers WHERE tenant_id = $1 AND workspace_id = $2 \
         RETURNING fix_id",
    )
    .bind(tenant_id)
    .bind(workspace_id)
    .fetch_optional(&mut **tx)
    .await
    .map_err(backend)?;
    if ended.flatten() != ends_repoint {
        return Err(StoreError::Backend(format!(
            "the publish names re-point fix {ends_repoint:?}, the store holds another"
        )));
    }
    if let Some(fix_id) = ends_repoint {
        sqlx::query(
            "UPDATE admin_fixes SET state = 'superseded', superseded_by = $3, \
                    settled_at = $4::timestamptz, settled_seq = $5 \
              WHERE tenant_id = $1 AND id = $2 AND state = 'unconfirmed'",
        )
        .bind(tenant_id)
        .bind(fix_id)
        .bind(release_id)
        .bind(at.as_str())
        .bind(seq)
        .execute(&mut **tx)
        .await
        .map_err(backend)?;
    }
    Ok(())
}

/// The revert of a `release_repoint` fix: its re-point ends, and only its
/// own (ADR-0089 d8).
pub(super) async fn fold_pointer_cleared(
    tx: &mut Transaction<'_, Postgres>,
    tenant_id: Uuid,
    workspace_id: Uuid,
    fix_id: Uuid,
) -> Result<(), StoreError> {
    let cleared = sqlx::query(
        "DELETE FROM release_pointers \
          WHERE tenant_id = $1 AND workspace_id = $2 AND fix_id = $3",
    )
    .bind(tenant_id)
    .bind(workspace_id)
    .bind(fix_id)
    .execute(&mut **tx)
    .await
    .map_err(backend)?;
    if cleared.rows_affected() != 1 {
        return Err(StoreError::Backend(format!(
            "workspace {workspace_id} holds no re-point of fix {fix_id}"
        )));
    }
    Ok(())
}

/// The revert of a `release_withdraw` fix: the release is published again,
/// its withdrawal cleared from the row; the journal keeps it (ADR-0089 d8).
pub(super) async fn fold_reinstated(
    tx: &mut Transaction<'_, Postgres>,
    tenant_id: Uuid,
    release_id: Uuid,
) -> Result<(), StoreError> {
    locked_in(tx, tenant_id, release_id, ReleaseState::Withdrawn).await?;
    sqlx::query(
        "UPDATE releases SET state = 'published', withdrawn_by_key_id = NULL, \
                withdrawn_by_person = NULL, withdrawn_at = NULL, withdraw_reason = NULL, \
                loosens_guardrail = false, acknowledged_by_key_id = NULL, \
                acknowledged_by_person = NULL, acknowledged_at = NULL \
          WHERE tenant_id = $1 AND id = $2",
    )
    .bind(tenant_id)
    .bind(release_id)
    .execute(&mut **tx)
    .await
    .map_err(backend)?;
    Ok(())
}

/// Settles `superseded`, naming `by`, the unconfirmed `release_repoint`
/// fix whose re-point an act ended: a later re-point, or a withdrawal of
/// the release it pointed at (ADR-0089 A6; review finding write-4).
async fn settle_ended_repoint(
    tx: &mut Transaction<'_, Postgres>,
    tenant_id: Uuid,
    fix_id: Uuid,
    by: Uuid,
    at: &EventTime,
    seq: i64,
) -> Result<(), StoreError> {
    sqlx::query(
        "UPDATE admin_fixes SET state = 'superseded', superseded_by = $3, \
                settled_at = $4::timestamptz, settled_seq = $5 \
          WHERE tenant_id = $1 AND id = $2 AND state = 'unconfirmed'",
    )
    .bind(tenant_id)
    .bind(fix_id)
    .bind(by)
    .bind(at.as_str())
    .bind(seq)
    .execute(&mut **tx)
    .await
    .map_err(backend)?;
    Ok(())
}

/// `workspace.release_withdrawn` (d9). A re-point to the withdrawn release
/// ends, and its unconfirmed fix is settled `superseded` naming it.
#[allow(
    clippy::too_many_arguments,
    reason = "one withdrawal's fold, its actor and the commit's instant and seq"
)]
pub(super) async fn fold_withdrawn(
    tx: &mut Transaction<'_, Postgres>,
    tenant_id: Uuid,
    seq: i64,
    at: &EventTime,
    release_id: Uuid,
    by: Actor<'_>,
    reason: Option<&str>,
    loosens_guardrail: bool,
) -> Result<(), StoreError> {
    let (by_key_id, by_person) = (by.key_id, by.person);
    locked_in(tx, tenant_id, release_id, ReleaseState::Published).await?;
    sqlx::query(
        "UPDATE releases SET state = 'withdrawn', withdrawn_by_key_id = $3, \
                withdrawn_by_person = $4, withdrawn_at = $5::timestamptz, withdraw_reason = $6, \
                loosens_guardrail = $7 \
          WHERE tenant_id = $1 AND id = $2",
    )
    .bind(tenant_id)
    .bind(release_id)
    .bind(by_key_id)
    .bind(by_person.map(Name::as_str))
    .bind(at.as_str())
    .bind(reason)
    .bind(loosens_guardrail)
    .execute(&mut **tx)
    .await
    .map_err(backend)?;
    let ended: Vec<Option<Uuid>> = sqlx::query_scalar(
        "DELETE FROM release_pointers WHERE tenant_id = $1 AND release_id = $2 \
         RETURNING fix_id",
    )
    .bind(tenant_id)
    .bind(release_id)
    .fetch_all(&mut **tx)
    .await
    .map_err(backend)?;
    for fix_id in ended.into_iter().flatten() {
        settle_ended_repoint(tx, tenant_id, fix_id, release_id, at, seq).await?;
    }
    Ok(())
}

/// `workspace.release_withdrawal_acknowledged` (d9).
pub(super) async fn fold_acknowledged(
    tx: &mut Transaction<'_, Postgres>,
    tenant_id: Uuid,
    at: &EventTime,
    release_id: Uuid,
    by_key_id: Uuid,
    by_person: Option<&Name>,
) -> Result<(), StoreError> {
    let (_, loosens, acknowledged) =
        locked_in(tx, tenant_id, release_id, ReleaseState::Withdrawn).await?;
    if !loosens || acknowledged {
        return Err(StoreError::Backend(format!(
            "release {release_id} has no loosening withdrawal to acknowledge"
        )));
    }
    sqlx::query(
        "UPDATE releases SET acknowledged_by_key_id = $3, acknowledged_by_person = $4, \
                acknowledged_at = $5::timestamptz \
          WHERE tenant_id = $1 AND id = $2",
    )
    .bind(tenant_id)
    .bind(release_id)
    .bind(by_key_id)
    .bind(by_person.map(Name::as_str))
    .bind(at.as_str())
    .execute(&mut **tx)
    .await
    .map_err(backend)?;
    Ok(())
}

/// An admin's re-point of `latest` (d13). A re-point it replaces has its
/// unconfirmed fix settled `superseded`, naming this one's fix.
pub(super) async fn fold_pointer_set(
    tx: &mut Transaction<'_, Postgres>,
    tenant_id: Uuid,
    seq: i64,
    pointer: &LatestPointer,
) -> Result<(), StoreError> {
    let (workspace_id, _, _) =
        locked_in(tx, tenant_id, pointer.release_id, ReleaseState::Published).await?;
    if workspace_id != pointer.workspace_id {
        return Err(StoreError::Backend(format!(
            "release {} is not a release of workspace {}",
            pointer.release_id, pointer.workspace_id
        )));
    }
    let replaced: Option<Option<Uuid>> = sqlx::query_scalar(
        "SELECT fix_id FROM release_pointers WHERE tenant_id = $1 AND workspace_id = $2 \
         FOR UPDATE",
    )
    .bind(tenant_id)
    .bind(pointer.workspace_id)
    .fetch_optional(&mut **tx)
    .await
    .map_err(backend)?;
    if let (Some(old), Some(new)) = (replaced.flatten(), pointer.fix_id)
        && old != new
    {
        settle_ended_repoint(tx, tenant_id, old, new, &pointer.at, seq).await?;
    }
    sqlx::query(
        "INSERT INTO release_pointers (tenant_id, workspace_id, release_id, latest_by, fix_id, \
                set_at) VALUES ($1, $2, $3, $4, $5, $6::timestamptz) \
         ON CONFLICT (tenant_id, workspace_id) DO UPDATE \
            SET release_id = EXCLUDED.release_id, latest_by = EXCLUDED.latest_by, \
                fix_id = EXCLUDED.fix_id, set_at = EXCLUDED.set_at",
    )
    .bind(tenant_id)
    .bind(pointer.workspace_id)
    .bind(pointer.release_id)
    .bind(pointer.latest_by.as_str())
    .bind(pointer.fix_id)
    .bind(pointer.at.as_str())
    .execute(&mut **tx)
    .await
    .map_err(backend)?;
    Ok(())
}

/// The ancestor walk the release reads share: the node and every ancestor.
const ANCESTRY: &str = "WITH RECURSIVE up AS ( \
        SELECT id, parent_id FROM workspaces WHERE tenant_id = $1 AND id = $2 \
        UNION ALL \
        SELECT w.id, w.parent_id FROM workspaces w JOIN up ON w.id = up.parent_id \
         WHERE w.tenant_id = $1)";

impl super::PgStore {
    pub(super) async fn pg_release(
        &self,
        tenant_id: Uuid,
        release_id: Uuid,
    ) -> Result<Option<ReleaseRecord>, StoreError> {
        let mut tx = self.pool.begin().await.map_err(backend)?;
        set_tenant(&mut tx, tenant_id).await?;
        let row = sqlx::query(&format!(
            "SELECT {} FROM releases WHERE tenant_id = $1 AND id = $2",
            release_columns()
        ))
        .bind(tenant_id)
        .bind(release_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(backend)?;
        tx.commit().await.map_err(backend)?;
        row.map(|r| release_from_row(tenant_id, &r)).transpose()
    }

    pub(super) async fn pg_releases(
        &self,
        tenant_id: Uuid,
        workspace_id: Option<Uuid>,
        state: Option<ReleaseState>,
    ) -> Result<Vec<ReleaseRecord>, StoreError> {
        let mut tx = self.pool.begin().await.map_err(backend)?;
        set_tenant(&mut tx, tenant_id).await?;
        let rows = sqlx::query(&format!(
            "SELECT {} FROM releases WHERE tenant_id = $1 \
                AND ($2::uuid IS NULL OR workspace_id = $2) \
                AND ($3::text IS NULL OR state = $3) \
              ORDER BY proposed_seq, id",
            release_columns()
        ))
        .bind(tenant_id)
        .bind(workspace_id)
        .bind(state.map(ReleaseState::as_str))
        .fetch_all(&mut *tx)
        .await
        .map_err(backend)?;
        tx.commit().await.map_err(backend)?;
        rows.iter()
            .map(|r| release_from_row(tenant_id, r))
            .collect()
    }

    pub(super) async fn pg_release_members(
        &self,
        tenant_id: Uuid,
        release_id: Uuid,
    ) -> Result<Vec<ReleaseMember>, StoreError> {
        let mut tx = self.pool.begin().await.map_err(backend)?;
        set_tenant(&mut tx, tenant_id).await?;
        let rows: Vec<MemberRow> = sqlx::query_as(
            "SELECT memory_id, workspace_id, claim_key, version, kind, digest, severity \
                   FROM release_members WHERE tenant_id = $1 AND release_id = $2 \
                  ORDER BY workspace_id, claim_key COLLATE \"C\", version",
        )
        .bind(tenant_id)
        .bind(release_id)
        .fetch_all(&mut *tx)
        .await
        .map_err(backend)?;
        tx.commit().await.map_err(backend)?;
        rows.into_iter().map(member_from_row).collect()
    }

    /// One member by its claim, through the manifest's unique
    /// `(tenant_id, release_id, workspace_id, claim_key)` index (#550).
    pub(super) async fn pg_release_member(
        &self,
        tenant_id: Uuid,
        release_id: Uuid,
        workspace_id: Uuid,
        claim_key: &str,
    ) -> Result<Option<ReleaseMember>, StoreError> {
        let mut tx = self.pool.begin().await.map_err(backend)?;
        set_tenant(&mut tx, tenant_id).await?;
        let row: Option<MemberRow> = sqlx::query_as(
            "SELECT memory_id, workspace_id, claim_key, version, kind, digest, severity \
                   FROM release_members WHERE tenant_id = $1 AND release_id = $2 \
                    AND workspace_id = $3 AND claim_key = $4",
        )
        .bind(tenant_id)
        .bind(release_id)
        .bind(workspace_id)
        .bind(claim_key)
        .fetch_optional(&mut *tx)
        .await
        .map_err(backend)?;
        tx.commit().await.map_err(backend)?;
        row.map(member_from_row).transpose()
    }

    pub(super) async fn pg_latest_published(
        &self,
        tenant_id: Uuid,
        workspace_id: Uuid,
    ) -> Result<Option<ReleaseRecord>, StoreError> {
        let mut tx = self.pool.begin().await.map_err(backend)?;
        set_tenant(&mut tx, tenant_id).await?;
        let rows = sqlx::query(&format!(
            "{ANCESTRY} SELECT {} FROM releases \
              WHERE tenant_id = $1 AND state = 'published' \
                AND workspace_id IN (SELECT id FROM up)",
            release_columns()
        ))
        .bind(tenant_id)
        .bind(workspace_id)
        .fetch_all(&mut *tx)
        .await
        .map_err(backend)?;
        let pointers: Vec<(Uuid, Uuid, Option<Uuid>, String)> = sqlx::query_as(&format!(
            "{ANCESTRY} SELECT workspace_id, release_id, fix_id, \
                    to_char(set_at AT TIME ZONE 'UTC', {TS}) \
               FROM release_pointers \
              WHERE tenant_id = $1 AND workspace_id IN (SELECT id FROM up)"
        ))
        .bind(tenant_id)
        .bind(workspace_id)
        .fetch_all(&mut *tx)
        .await
        .map_err(backend)?;
        tx.commit().await.map_err(backend)?;
        let releases: Vec<ReleaseRecord> = rows
            .iter()
            .map(|r| release_from_row(tenant_id, r))
            .collect::<Result<_, _>>()?;
        let pointers: Vec<LatestPointer> = pointers
            .into_iter()
            .map(|(workspace_id, release_id, fix_id, at)| {
                Ok(LatestPointer {
                    workspace_id,
                    release_id,
                    latest_by: LatestBy::AdminFix,
                    fix_id,
                    at: EventTime::parse(&at).map_err(backend)?,
                })
            })
            .collect::<Result<_, StoreError>>()?;
        Ok(resolve_latest(&releases, &pointers).cloned())
    }

    pub(super) async fn pg_has_release(
        &self,
        tenant_id: Uuid,
        workspace_id: Uuid,
    ) -> Result<bool, StoreError> {
        let mut tx = self.pool.begin().await.map_err(backend)?;
        set_tenant(&mut tx, tenant_id).await?;
        let held: bool = sqlx::query_scalar(&format!(
            "{ANCESTRY} SELECT EXISTS (SELECT 1 FROM releases \
              WHERE tenant_id = $1 AND state IN ('published', 'withdrawn') \
                AND workspace_id IN (SELECT id FROM up))"
        ))
        .bind(tenant_id)
        .bind(workspace_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(backend)?;
        tx.commit().await.map_err(backend)?;
        Ok(held)
    }

    pub(super) async fn pg_release_pointer(
        &self,
        tenant_id: Uuid,
        workspace_id: Uuid,
    ) -> Result<Option<LatestPointer>, StoreError> {
        let mut tx = self.pool.begin().await.map_err(backend)?;
        set_tenant(&mut tx, tenant_id).await?;
        let row: Option<(Uuid, Option<Uuid>, String)> = sqlx::query_as(&format!(
            "SELECT release_id, fix_id, to_char(set_at AT TIME ZONE 'UTC', {TS}) \
               FROM release_pointers WHERE tenant_id = $1 AND workspace_id = $2"
        ))
        .bind(tenant_id)
        .bind(workspace_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(backend)?;
        tx.commit().await.map_err(backend)?;
        row.map(|(release_id, fix_id, at)| {
            Ok(LatestPointer {
                workspace_id,
                release_id,
                latest_by: LatestBy::AdminFix,
                fix_id,
                at: EventTime::parse(&at).map_err(backend)?,
            })
        })
        .transpose()
    }

    pub(super) async fn pg_release_gates(
        &self,
        tenant_id: Uuid,
        release_id: Uuid,
    ) -> Result<Vec<oml_app::domain::release::GateRecord>, StoreError> {
        use oml_app::domain::release::{Gate, GateOutcome, GateRecord};
        let mut tx = self.pool.begin().await.map_err(backend)?;
        set_tenant(&mut tx, tenant_id).await?;
        type Row = (String, String, String, String, Option<Value>, Option<Value>);
        let rows: Vec<Row> = sqlx::query_as(
            "SELECT gate, manifest_digest, outcome, server_version, detail, override_record \
               FROM release_gates \
              WHERE tenant_id = $1 AND release_id = $2 ORDER BY gate",
        )
        .bind(tenant_id)
        .bind(release_id)
        .fetch_all(&mut *tx)
        .await
        .map_err(backend)?;
        tx.commit().await.map_err(backend)?;
        let mut out: Vec<GateRecord> = rows
            .into_iter()
            .map(
                |(gate, manifest_digest, outcome, server_version, detail, overrides)| {
                    Ok(GateRecord {
                        gate: Gate::parse(&gate)
                            .ok_or_else(|| StoreError::Backend(format!("gate {gate}")))?,
                        manifest_digest,
                        outcome: GateOutcome::parse(&outcome)
                            .ok_or_else(|| StoreError::Backend(format!("outcome {outcome}")))?,
                        server_version,
                        detail: detail.unwrap_or(Value::Null),
                        overrides: overrides
                            .as_ref()
                            .and_then(Value::as_array)
                            .map(|a| {
                                a.iter()
                                    .filter_map(oml_app::domain::release::GateOverride::from_json)
                                    .collect()
                            })
                            .unwrap_or_default(),
                    })
                },
            )
            .collect::<Result<_, StoreError>>()?;
        out.sort_by_key(|g| g.gate);
        Ok(out)
    }
}
