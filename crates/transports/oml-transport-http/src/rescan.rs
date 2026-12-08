//! `GET /v2/admin/rescan` (ADR-0065 d13): an admin key rescans the versions
//! its tenant stores, a window of the journal at a time, and reads what the
//! scanner would refuse or hold by rule and place, never by value. It
//! changes nothing and journals nothing.

use std::collections::HashMap;

use axum::extract::{Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use serde_json::{Value, json};

use oml_app::app::{RESCAN_MAX_EVENTS, RescanReport};
use oml_app::ports::{Clock, ConnectionStore, IdGen, JournalStore, Scanner, Signer, WebStore};

use crate::error::{ApiError, ErrorContext, map_app_error};
use crate::traffic::Rid;
use crate::{ApiState, bearer, finish, json_response, retry_chain};

/// openapi.yaml `RescanReport`.
fn report_json(
    r: &RescanReport,
    fixes: &oml_app::app::FixStats,
    public: &oml_app::app::PublicStats,
) -> Value {
    let action = |veto: bool| if veto { "veto" } else { "hold" };
    let mut report = json!({
        "scanner_version": r.scanner_version,
        "scanned": r.scanned,
        "findings": r.hits.iter().map(|h| json!({
            "artifact_id": h.artifact_id.to_string(),
            "workspace_id": h.workspace_id.to_string(),
            "version": h.version,
            "state": h.state.as_str(),
            "class": h.finding.class,
            "rule": h.finding.rule,
            "action": action(h.finding.veto),
            "at": h.finding.at,
            "field": h.field,
            "origin": h.origin,
        })).collect::<Vec<_>>(),
        "scanned_by_origin": r.scanned_by_origin,
        "by_rule": r.by_rule.iter().map(|(class, rule, veto, count)| json!({
            "class": class, "rule": rule, "action": action(*veto), "count": count,
        })).collect::<Vec<_>>(),
        "next_after_seq": r.next_after_seq,
        "recorded": r.recorded,
        "held_unrescanned": r.held_unrescanned,
        "rescan_due": r.rescan_due,
        "findings_unlisted": r.findings_unlisted,
        "promoted_unapproved": r.promoted_unapproved,
        "withdrawn_in_queue": r.withdrawn_in_queue,
        "instructions_without_person_approval": r.instructions_without_person_approval,
        "held_successors_stranded": r.held_successors_stranded,
        "erased_keys_live": r.erased_keys_live,
        "investigations_open_long": r.investigations_open_long,
        "investigations_past_pages": r.investigations_past_pages,
        "fixes_unconfirmed": fixes.unconfirmed,
        "fix_oldest_unconfirmed_seconds": fixes.oldest_unconfirmed_seconds,
        "fixes_loosening_guardrail": fixes.loosening_guardrail,
        "fixes_without_person_reviewer": fixes.without_person_reviewer,
        "fixes_admin_person_only": fixes.admin_person_only,
        "fixes_reverted": fixes.reverted,
        "key_links_pending": fixes.links_pending,
        "web_emails_pending": fixes.emails_pending,
        "admin_acts_pending": fixes.acts_pending,
        "admin_act_oldest_pending_seconds": fixes.act_oldest_pending_seconds,
        "admin_erase_shreds_pending": fixes.shreds_pending,
        "admin_erase_shred_oldest_seconds": fixes.shred_oldest_pending_seconds,
        "admin_acts_sole_admin": fixes.acts_sole_admin,
        "sole_admin": fixes.sole_admin,
        "admin_acts_without_reason": fixes.acts_without_reason,
        "admin_acts_expired": fixes.acts_expired,
        "admin_acts_offensive": fixes.acts_offensive,
        "admin_timeboxes_unsettled": fixes.timeboxes_unsettled,
        "admin_narrowing_burst": fixes.narrowing_burst,
        "admin_keys_suspended": fixes.keys_suspended,
        "admin_keys_unlinked_suspended": fixes.keys_unlinked_suspended,
        "admin_unlinked_days_left": fixes.unlinked_days_left,
        "admin_disputes_open": fixes.disputes_open,
    });
    // The doctor's `workspace.public` and `workspace.public_ineligible`
    // (ADR-0098 d9), added apart so the one literal stays under the macro's
    // recursion limit.
    if let Some(obj) = report.as_object_mut() {
        obj.insert(
            "public_workspaces".to_owned(),
            public
                .public
                .iter()
                .map(|w| {
                    json!({
                        "workspace_id": w.workspace_id,
                        "name": w.name,
                        "since": w.flag.since.as_ref().map(|at| at.as_str()),
                        "act_id": w.flag.act_id,
                        "sole_admin": w.flag.sole_admin,
                        "served_rows": w.served_rows,
                    })
                })
                .collect(),
        );
        obj.insert("public_ineligible".to_owned(), json!(public.ineligible));
        // The re-link's doctor lines (ADR-0097, amendment of 2026-12-05).
        for (field, value) in [
            ("admin_relinks_pending", json!(fixes.relinks_pending)),
            (
                "admin_relink_oldest_pending_seconds",
                json!(fixes.relink_oldest_pending_seconds),
            ),
            (
                "keys_disabled_person_unmanaged",
                json!(fixes.keys_disabled_person_unmanaged),
            ),
            (
                "keys_disabled_persons_unmanaged",
                json!(fixes.disabled_persons_unmanaged),
            ),
            ("keys_relink_paused", json!(fixes.keys_relink_paused)),
            (
                "keys_relink_paused_oldest_seconds",
                json!(fixes.relink_paused_oldest_seconds),
            ),
            (
                "keys_relink_back_skipped",
                json!(fixes.keys_relink_back_skipped),
            ),
            (
                "keys_relink_back_skipped_holders",
                json!(fixes.relink_back_skipped_holders),
            ),
        ] {
            obj.insert(field.to_owned(), value);
        }
        // Doctor's `skill.held_successor_stranded` (ADR-0080 R21; #481).
        obj.insert(
            "stranded_skills".to_owned(),
            r.stranded_skills
                .iter()
                .map(|s| json!({ "workspace": s.workspace, "name": s.name }))
                .collect(),
        );
        // Doctor's `binding.fallback` and `release.none_published`, since
        // this process started (ADR-0085 d12, D2).
        obj.insert(
            "binding_fallback_keys".to_owned(),
            json!(fixes.binding_fallback_keys),
        );
        obj.insert(
            "release_none_published_refusals".to_owned(),
            json!(fixes.none_published_refusals),
        );
        // Doctor's `release.notes_key_taken`, since this process started
        // (ADR-0085 O6, N5 of 2026-12-03).
        obj.insert(
            "release_notes_key_taken_refusals".to_owned(),
            json!(fixes.notes_key_taken_refusals),
        );
        // Doctor's `binding.reviewer_tip_reads`, R1(a)'s reads apart from
        // D2's fallbacks (ADR-0085 R1; finding r2-new-5).
        obj.insert(
            "binding_reviewer_tip_read_keys".to_owned(),
            json!(fixes.reviewer_tip_read_keys),
        );
        // Doctor's `binding.tip_agent_key` (ADR-0085 d7, d12).
        obj.insert(
            "binding_tip_agent_keys".to_owned(),
            json!(fixes.tip_agent_keys),
        );
        // Doctor's `operator.settlement_due` (ADR-0097 d19) and
        // `key.issuer_unexpected_shape` (d18).
        obj.insert(
            "operator_settlements_due".to_owned(),
            json!(fixes.settlements_due),
        );
        obj.insert(
            "key_issuer_unexpected_shape".to_owned(),
            json!(fixes.issuer_unexpected_shape),
        );
        // Doctor's `release.degraded` and `release.withdrawal_unacknowledged`
        // (ADR-0085 d9, d12).
        obj.insert(
            "releases_degraded".to_owned(),
            json!(fixes.releases_degraded),
        );
        obj.insert(
            "release_withdrawals_unacknowledged".to_owned(),
            json!(fixes.release_withdrawals_unacknowledged),
        );
        // Doctor's `release.repointed` (ADR-0085 d13; A3 of 2026-11-30).
        obj.insert(
            "releases_repointed".to_owned(),
            json!(fixes.releases_repointed),
        );
        // Doctor's gate lines (ADR-0086 d2, d6, Consequences; decision 15).
        for (field, value) in [
            (
                "proposals_without_gate_run",
                fixes.proposals_without_gate_run,
            ),
            ("proposals_gate_blocked", fixes.proposals_gate_blocked),
            ("gate_impact_stale", fixes.proposals_impact_stale),
            ("releases_overridden", fixes.releases_overridden),
            ("gate_runs_scope_refused", fixes.gate_runs_scope_refused),
            ("test_runs_capped", fixes.test_runs_capped),
        ] {
            obj.insert(field.to_owned(), json!(value));
        }
        // Doctor's `admin.recovery_pending`, `admin.recovery_overdue`,
        // `auth.log_coverage` and `auth.log_write_failed` (ADR-0097 d19;
        // answers 22, 24).
        obj.insert(
            "admin_recoveries_pending".to_owned(),
            json!(fixes.recoveries_pending),
        );
        obj.insert(
            "admin_recoveries_overdue".to_owned(),
            json!(fixes.recoveries_overdue),
        );
        obj.insert(
            "auth_log_coverage_days".to_owned(),
            json!(fixes.authentication_coverage_days),
        );
        obj.insert(
            "auth_log_write_failures".to_owned(),
            json!(fixes.authentication_write_failures),
        );
    }
    report
}

impl<J, S, C, I, Sc> ApiState<J, S, C, I, Sc>
where
    J: JournalStore + ConnectionStore + WebStore + Clone + 'static,
    S: Signer + 'static,
    C: Clock + 'static,
    I: IdGen + 'static,
    Sc: Scanner + 'static,
{
    /// `GET /v2/admin/rescan?after_seq=&limit=`, admin by key role.
    pub(crate) async fn rescan_route(
        State(st): State<Self>,
        rid: Rid,
        Query(params): Query<HashMap<String, String>>,
        headers: HeaderMap,
    ) -> Response {
        Self::rescan_call(&st, &rid, &params, &headers, false).await
    }

    /// `POST /v2/admin/rescan?after_seq=&limit=`, admin by key role: the
    /// read, and the window's held versions' findings recorded under the
    /// server's rule set (ADR-0065 d15; ADR-0074 d28). No Idempotency-Key:
    /// a repeat re-reads and re-journals, and leaves the same state.
    pub(crate) async fn rescan_record_route(
        State(st): State<Self>,
        rid: Rid,
        Query(params): Query<HashMap<String, String>>,
        headers: HeaderMap,
    ) -> Response {
        Self::rescan_call(&st, &rid, &params, &headers, true).await
    }

    async fn rescan_call(
        st: &Self,
        rid: &Rid,
        params: &HashMap<String, String>,
        headers: &HeaderMap,
        record_held: bool,
    ) -> Response {
        let result = async {
            if record_held {
                st.require_writes_open()?;
            }
            let token = bearer(headers)?;
            let after_seq: u64 = match params.get("after_seq") {
                None => 0,
                Some(s) => s.parse().map_err(|_| {
                    ApiError::validation("after_seq must be a non-negative integer")
                })?,
            };
            let limit: usize = match params.get("limit") {
                None => RESCAN_MAX_EVENTS,
                Some(s) => s
                    .parse()
                    .ok()
                    .filter(|l| (1..=RESCAN_MAX_EVENTS).contains(l))
                    .ok_or_else(|| {
                        ApiError::validation(format!(
                            "limit must be between 1 and {RESCAN_MAX_EVENTS}"
                        ))
                    })?,
            };
            let report = if record_held {
                retry_chain(|| st.app.rescan_record_held(&token, after_seq, limit)).await
            } else {
                st.app.rescan(&token, after_seq, limit).await
            }
            .map_err(|e| map_app_error(e, ErrorContext::Write))?;
            let fixes = st
                .app
                .admin_fix_stats(&token)
                .await
                .map_err(|e| map_app_error(e, ErrorContext::Write))?;
            let public = st
                .app
                .admin_public_stats(&token)
                .await
                .map_err(|e| map_app_error(e, ErrorContext::Write))?;
            let flagged = st
                .app
                .admin_flagged_creates(&token)
                .await
                .map_err(|e| map_app_error(e, ErrorContext::Write))?;
            let names = st
                .app
                .admin_binding_names(&token)
                .await
                .map_err(|e| map_app_error(e, ErrorContext::Write))?;
            let (writers, writer_count) = st
                .app
                .admin_user_root_writers(&token)
                .await
                .map_err(|e| map_app_error(e, ErrorContext::Write))?;
            let mut body = report_json(&report, &fixes, &public);
            // Doctor's user-root lines for an admin (ADR-0044 d16; #345):
            // the tenant keys a person's root refuses new memories, named to
            // an admin key and counted to a maintenance key.
            if let Some(obj) = body.as_object_mut() {
                obj.insert("user_root_write_keys".to_owned(), json!(writers.keys));
                obj.insert(
                    "user_root_write_key_count".to_owned(),
                    json!(writer_count),
                );
                obj.insert(
                    "user_root_universe_write_key_count".to_owned(),
                    json!(writers.universe_subtree),
                );
            }
            // Doctor's binding lines that name keys (ADR-0085 d12;
            // decisions 3 and 4 of 2026-11-29): ids alone, none to a
            // maintenance key.
            if let Some(obj) = body.as_object_mut() {
                obj.insert(
                    "binding_withdrawn_pins".to_owned(),
                    names
                        .withdrawn_pins
                        .iter()
                        .map(|(key_id, workspace_id, label)| {
                            json!({ "key_id": key_id, "workspace_id": workspace_id, "label": label })
                        })
                        .collect(),
                );
                obj.insert(
                    "binding_guardrail_fallbacks".to_owned(),
                    names
                        .guardrail_fallbacks
                        .iter()
                        .map(|(key_id, workspace_id)| {
                            json!({ "key_id": key_id, "workspace_id": workspace_id })
                        })
                        .collect(),
                );
                obj.insert(
                    "binding_one_person_keys".to_owned(),
                    json!(names.one_person_keys),
                );
                obj.insert(
                    "binding_reviewer_tip_keys".to_owned(),
                    json!(names.reviewer_tip_keys),
                );
                obj.insert(
                    "binding_reviewer_tip_lapsed_keys".to_owned(),
                    json!(names.reviewer_tip_lapsed),
                );
                obj.insert("tenant_persons".to_owned(), json!(names.persons));
                obj.insert(
                    "binding_withdrawn_pin_keys".to_owned(),
                    json!(fixes.withdrawn_pin_keys),
                );
                obj.insert(
                    "binding_guardrail_fallback_count".to_owned(),
                    json!(fixes.guardrail_fallbacks),
                );
                obj.insert(
                    "binding_one_person_key_count".to_owned(),
                    json!(fixes.one_person_keys),
                );
                obj.insert(
                    "binding_reviewer_tip_key_count".to_owned(),
                    json!(fixes.reviewer_tip_keys),
                );
                obj.insert(
                    "binding_reviewer_tip_lapsed_key_count".to_owned(),
                    json!(fixes.reviewer_tip_lapsed),
                );
            }
            // Doctor's `notice.mail_unconfigured` and
            // `notice.mail_delivery_failed` (ADR-0097 d20; answer 14).
            if let (Some(obj), Value::Object(mail)) = (body.as_object_mut(), st.mail_report()) {
                obj.extend(mail);
            }
            // Doctor's `workspace.flagged_creates` (ADR-0097 d31, the
            // operator's decision of 2026-11-27).
            if let Some(obj) = body.as_object_mut() {
                obj.insert(
                    "flagged_creates".to_owned(),
                    flagged
                        .iter()
                        .map(|(key_id, workspaces)| {
                            json!({ "key_id": key_id, "workspaces": workspaces })
                        })
                        .collect(),
                );
            }
            Ok(json_response(StatusCode::OK, &body))
        }
        .await;
        finish(rid, result)
    }
}
