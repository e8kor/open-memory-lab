//! Test runs, impact reports and gate lists in PostgreSQL (migrations 0082
//! and 0084; ADR-0086 d2, d3, d6; ADR-0087 d3, d7; decision 15 of
//! 2026-11-29): their folds and the reads their ports answer.

use oml_app::domain::EventTime;
use oml_app::domain::name::Name;
use oml_app::domain::release::{GateList, GateRecord};
use oml_app::domain::test_case::{Outcome, RESULT_RETENTION_DAYS};
use oml_app::ports::StoreError;
use oml_app::types::{CaseOutcome, GateListProposal, ImpactRecord, ProposalEnd, TestRunRecord};
use serde_json::Value;
use sqlx::{Postgres, Transaction};
use uuid::Uuid;

use super::releases::upsert_gate;
use super::{PgStore, backend, set_tenant};

const TS: &str = "'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"'";

fn cases_json(cases: &[CaseOutcome]) -> Value {
    Value::Array(cases.iter().map(CaseOutcome::to_json).collect())
}

fn cases_of(v: &Value) -> Vec<CaseOutcome> {
    v.as_array()
        .map(|a| {
            a.iter()
                .filter_map(|c| {
                    Some(CaseOutcome {
                        claim_key: c.get("claim_key")?.as_str()?.to_owned(),
                        artifact_id: Uuid::parse_str(c.get("artifact_id")?.as_str()?).ok()?,
                        version: u32::try_from(c.get("version")?.as_u64()?).ok()?,
                        outcome: Outcome::parse(c.get("outcome")?.as_str()?)?,
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

/// `workspace.test_run` (migration 0082): the run's row, the account's
/// `test_runs` meter counted once, the tenant's runs older than 90 days
/// dropped, and a gate run's gate 3 record upserted.
pub(super) async fn fold_test_run(
    tx: &mut Transaction<'_, Postgres>,
    tenant_id: Uuid,
    seq: i64,
    at: &EventTime,
    run: &TestRunRecord,
    gate: Option<&(Uuid, GateRecord)>,
) -> Result<(), StoreError> {
    sqlx::query(
        "DELETE FROM test_runs WHERE tenant_id = $1 \
           AND created_at < $2::timestamptz - make_interval(days => $3)",
    )
    .bind(tenant_id)
    .bind(at.as_str())
    .bind(i32::try_from(RESULT_RETENTION_DAYS).map_err(backend)?)
    .execute(&mut **tx)
    .await
    .map_err(backend)?;
    sqlx::query(
        "INSERT INTO test_runs (tenant_id, id, workspace_id, key_id, user_root, against, \
                release_id, target_digest, scope_digest, server_version, gate, cases, results, \
                created_at, created_seq) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14::timestamptz, $15)",
    )
    .bind(tenant_id)
    .bind(run.run_id)
    .bind(run.workspace_id)
    .bind(run.key_id)
    .bind(run.user_root)
    .bind(&run.against)
    .bind(run.release_id)
    .bind(&run.target_digest)
    .bind(&run.scope_digest)
    .bind(&run.server_version)
    .bind(run.gate)
    .bind(cases_json(&run.cases))
    .bind(&run.results)
    .bind(at.as_str())
    .bind(seq)
    .execute(&mut **tx)
    .await
    .map_err(backend)?;
    if let Some(root) = run.user_root {
        sqlx::query(
            "INSERT INTO account_meters (tenant_id, user_root) VALUES ($1, $2) \
             ON CONFLICT (tenant_id, user_root) DO NOTHING",
        )
        .bind(tenant_id)
        .bind(root)
        .execute(&mut **tx)
        .await
        .map_err(backend)?;
        sqlx::query(
            "INSERT INTO account_activity (tenant_id, user_root, day, test_runs) \
             VALUES ($1, $2, ($3)::date, 1) ON CONFLICT (tenant_id, user_root, day) \
             DO UPDATE SET test_runs = account_activity.test_runs + 1",
        )
        .bind(tenant_id)
        .bind(root)
        .bind(oml_app::domain::usage::day_of(at))
        .execute(&mut **tx)
        .await
        .map_err(backend)?;
    }
    if let Some((release_id, record)) = gate {
        upsert_gate(tx, tenant_id, *release_id, (at, seq), record).await?;
    }
    Ok(())
}

/// `workspace.impact_report` (migration 0084): the cached report for its
/// candidate and read scope, and a ratifier's gate 4 record.
pub(super) async fn fold_impact(
    tx: &mut Transaction<'_, Postgres>,
    tenant_id: Uuid,
    seq: i64,
    at: &EventTime,
    report: &ImpactRecord,
    gate: Option<&GateRecord>,
) -> Result<(), StoreError> {
    sqlx::query(
        "INSERT INTO impact_reports (tenant_id, release_id, scope_digest, workspace_id, \
                manifest_digest, key_id, report, report_digest, computed_at, computed_seq) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9::timestamptz, $10) \
         ON CONFLICT (tenant_id, release_id, scope_digest) DO UPDATE SET \
                manifest_digest = EXCLUDED.manifest_digest, key_id = EXCLUDED.key_id, \
                report = EXCLUDED.report, report_digest = EXCLUDED.report_digest, \
                computed_at = EXCLUDED.computed_at, computed_seq = EXCLUDED.computed_seq",
    )
    .bind(tenant_id)
    .bind(report.release_id)
    .bind(&report.scope_digest)
    .bind(report.workspace_id)
    .bind(&report.manifest_digest)
    .bind(report.key_id)
    .bind(&report.report)
    .bind(&report.report_digest)
    .bind(at.as_str())
    .bind(seq)
    .execute(&mut **tx)
    .await
    .map_err(backend)?;
    if let Some(record) = gate {
        upsert_gate(tx, tenant_id, report.release_id, (at, seq), record).await?;
    }
    Ok(())
}

/// `workspace.gate_override`: the gate's record replaced; a gate with no
/// record is refused.
pub(super) async fn fold_overridden(
    tx: &mut Transaction<'_, Postgres>,
    tenant_id: Uuid,
    seq: i64,
    at: &EventTime,
    release_id: Uuid,
    record: &GateRecord,
) -> Result<(), StoreError> {
    let held: Option<i32> = sqlx::query_scalar(
        "SELECT 1 FROM release_gates WHERE tenant_id = $1 AND release_id = $2 AND gate = $3 \
         FOR UPDATE",
    )
    .bind(tenant_id)
    .bind(release_id)
    .bind(record.gate.as_str())
    .fetch_optional(&mut **tx)
    .await
    .map_err(backend)?;
    if held.is_none() {
        return Err(StoreError::Backend(format!(
            "release {release_id} holds no {} gate to override",
            record.gate.as_str()
        )));
    }
    upsert_gate(tx, tenant_id, release_id, (at, seq), record).await
}

/// `workspace.gates_proposed` (migration 0084).
pub(super) async fn fold_gates_proposed(
    tx: &mut Transaction<'_, Postgres>,
    tenant_id: Uuid,
    seq: i64,
    at: &EventTime,
    p: &GateListProposal,
) -> Result<(), StoreError> {
    sqlx::query(
        "INSERT INTO gate_lists (tenant_id, id, workspace_id, gates, proposer_key_id, \
                proposer_person, proposed_at, proposed_seq) \
         VALUES ($1, $2, $3, $4, $5, $6, $7::timestamptz, $8)",
    )
    .bind(tenant_id)
    .bind(p.proposal_id)
    .bind(p.workspace_id)
    .bind(p.gates.names())
    .bind(p.proposer_key_id)
    .bind(p.proposer_person.as_ref().map(Name::as_str))
    .bind(at.as_str())
    .bind(seq)
    .execute(&mut **tx)
    .await
    .map_err(backend)?;
    Ok(())
}

/// `workspace.gates_set`: the pending proposal ratified; one already
/// ratified, or none, is refused.
pub(super) async fn fold_gates_set(
    tx: &mut Transaction<'_, Postgres>,
    tenant_id: Uuid,
    seq: i64,
    at: &EventTime,
    proposal_id: Uuid,
    ratifier_key_id: Uuid,
) -> Result<(), StoreError> {
    let done = sqlx::query(
        "UPDATE gate_lists SET ratifier_key_id = $3, ratified_at = $4::timestamptz, \
                ratified_seq = $5 \
          WHERE tenant_id = $1 AND id = $2 AND ratifier_key_id IS NULL AND ended IS NULL",
    )
    .bind(tenant_id)
    .bind(proposal_id)
    .bind(ratifier_key_id)
    .bind(at.as_str())
    .bind(seq)
    .execute(&mut **tx)
    .await
    .map_err(backend)?;
    if done.rows_affected() != 1 {
        return Err(StoreError::Backend(format!(
            "gate-list proposal {proposal_id} is not pending"
        )));
    }
    Ok(())
}

/// `workspace.gates_withdrawn` or `workspace.gates_rejected` (migration
/// 0089; ADR-0086 F1-1): the pending proposal ends `end` by `key_id`; one
/// no longer pending, or none, is refused.
pub(super) async fn fold_gates_ended(
    tx: &mut Transaction<'_, Postgres>,
    tenant_id: Uuid,
    seq: i64,
    proposal_id: Uuid,
    end: ProposalEnd,
    key_id: Uuid,
) -> Result<(), StoreError> {
    let done = sqlx::query(
        "UPDATE gate_lists SET ended = $3, ended_by_key_id = $4, ended_seq = $5 \
          WHERE tenant_id = $1 AND id = $2 AND ratifier_key_id IS NULL AND ended IS NULL",
    )
    .bind(tenant_id)
    .bind(proposal_id)
    .bind(end.as_str())
    .bind(key_id)
    .bind(seq)
    .execute(&mut **tx)
    .await
    .map_err(backend)?;
    if done.rows_affected() != 1 {
        return Err(StoreError::Backend(format!(
            "gate-list proposal {proposal_id} is not pending"
        )));
    }
    Ok(())
}

fn time(s: &str) -> Result<EventTime, StoreError> {
    EventTime::parse(s).map_err(backend)
}

impl PgStore {
    pub(super) async fn pg_test_run(
        &self,
        tenant_id: Uuid,
        run_id: Uuid,
    ) -> Result<Option<TestRunRecord>, StoreError> {
        type Row = (
            Uuid,
            Uuid,
            Option<Uuid>,
            String,
            Option<Uuid>,
            String,
            String,
            String,
            bool,
            Value,
            Value,
            String,
        );
        let mut tx = self.pool.begin().await.map_err(backend)?;
        set_tenant(&mut tx, tenant_id).await?;
        let row: Option<Row> = sqlx::query_as(&format!(
            "SELECT workspace_id, key_id, user_root, against, release_id, target_digest, \
                    scope_digest, server_version, gate, cases, results, \
                    to_char(created_at AT TIME ZONE 'UTC', {TS}) \
               FROM test_runs WHERE tenant_id = $1 AND id = $2"
        ))
        .bind(tenant_id)
        .bind(run_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(backend)?;
        tx.commit().await.map_err(backend)?;
        row.map(
            |(
                workspace_id,
                key_id,
                user_root,
                against,
                release_id,
                target_digest,
                scope_digest,
                server_version,
                gate,
                cases,
                results,
                created_at,
            )| {
                Ok(TestRunRecord {
                    run_id,
                    tenant_id,
                    workspace_id,
                    key_id,
                    user_root,
                    against,
                    release_id,
                    target_digest,
                    scope_digest,
                    server_version,
                    gate,
                    cases: cases_of(&cases),
                    results,
                    created_at: time(&created_at)?,
                })
            },
        )
        .transpose()
    }

    pub(super) async fn pg_test_runs_since(
        &self,
        tenant_id: Uuid,
        workspace_id: Uuid,
        since: &EventTime,
        gate: bool,
    ) -> Result<u32, StoreError> {
        let mut tx = self.pool.begin().await.map_err(backend)?;
        set_tenant(&mut tx, tenant_id).await?;
        let n: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM test_runs \
              WHERE tenant_id = $1 AND workspace_id = $2 AND created_at >= $3::timestamptz \
                AND gate = $4",
        )
        .bind(tenant_id)
        .bind(workspace_id)
        .bind(since.as_str())
        .bind(gate)
        .fetch_one(&mut *tx)
        .await
        .map_err(backend)?;
        tx.commit().await.map_err(backend)?;
        Ok(u32::try_from(n).unwrap_or(u32::MAX))
    }

    pub(super) async fn pg_impact_report(
        &self,
        tenant_id: Uuid,
        release_id: Uuid,
        scope_digest: &str,
    ) -> Result<Option<ImpactRecord>, StoreError> {
        type Row = (Uuid, String, Uuid, Value, String, String);
        let mut tx = self.pool.begin().await.map_err(backend)?;
        set_tenant(&mut tx, tenant_id).await?;
        let row: Option<Row> = sqlx::query_as(&format!(
            "SELECT workspace_id, manifest_digest, key_id, report, report_digest, \
                    to_char(computed_at AT TIME ZONE 'UTC', {TS}) \
               FROM impact_reports \
              WHERE tenant_id = $1 AND release_id = $2 AND scope_digest = $3"
        ))
        .bind(tenant_id)
        .bind(release_id)
        .bind(scope_digest)
        .fetch_optional(&mut *tx)
        .await
        .map_err(backend)?;
        tx.commit().await.map_err(backend)?;
        row.map(
            |(workspace_id, manifest_digest, key_id, report, report_digest, computed_at)| {
                Ok(ImpactRecord {
                    tenant_id,
                    release_id,
                    workspace_id,
                    manifest_digest,
                    scope_digest: scope_digest.to_owned(),
                    key_id,
                    report,
                    report_digest,
                    computed_at: time(&computed_at)?,
                })
            },
        )
        .transpose()
    }

    pub(super) async fn pg_gate_lists(
        &self,
        tenant_id: Uuid,
        workspace_id: Option<Uuid>,
    ) -> Result<Vec<GateListProposal>, StoreError> {
        type Row = (
            Uuid,
            Uuid,
            Vec<String>,
            Uuid,
            Option<String>,
            Option<Uuid>,
            String,
            Option<String>,
            Option<String>,
            Option<Uuid>,
        );
        let mut tx = self.pool.begin().await.map_err(backend)?;
        set_tenant(&mut tx, tenant_id).await?;
        let rows: Vec<Row> = sqlx::query_as(&format!(
            "SELECT id, workspace_id, gates, proposer_key_id, proposer_person, ratifier_key_id, \
                    to_char(proposed_at AT TIME ZONE 'UTC', {TS}), \
                    to_char(ratified_at AT TIME ZONE 'UTC', {TS}), ended, ended_by_key_id \
               FROM gate_lists \
              WHERE tenant_id = $1 AND ($2::uuid IS NULL OR workspace_id = $2) \
              ORDER BY proposed_seq"
        ))
        .bind(tenant_id)
        .bind(workspace_id)
        .fetch_all(&mut *tx)
        .await
        .map_err(backend)?;
        tx.commit().await.map_err(backend)?;
        rows.into_iter()
            .map(
                |(
                    id,
                    workspace_id,
                    gates,
                    proposer_key_id,
                    person,
                    ratifier,
                    at,
                    ratified_at,
                    ended,
                    ended_by_key_id,
                )| {
                    Ok(GateListProposal {
                        proposal_id: id,
                        tenant_id,
                        workspace_id,
                        gates: GateList::from_names(&gates)
                            .map_err(|w| StoreError::Backend(format!("gate list names {w:?}")))?,
                        ratified: ratifier.is_some(),
                        proposer_key_id,
                        proposer_person: person
                            .map(|p| Name::parse(&p).map_err(backend))
                            .transpose()?,
                        ratifier_key_id: ratifier,
                        proposed_at: time(&at)?,
                        ratified_at: ratified_at.as_deref().map(time).transpose()?,
                        ended: ended
                            .map(|e| {
                                ProposalEnd::parse(&e).ok_or_else(|| {
                                    StoreError::Backend(format!("gate list ended {e:?}"))
                                })
                            })
                            .transpose()?,
                        ended_by_key_id,
                    })
                },
            )
            .collect()
    }
}
