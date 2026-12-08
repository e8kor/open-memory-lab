//! Workspace releases (ADR-0085 d1-d4, d9, d10, d12; the amendments of
//! 2026-11-18, D3 and `same_user_only`; O4; ADR-0086 d6 with decision 1 of
//! 2026-11-29): one person's reviewer key cuts a candidate, another
//! person's publishes it and binds its label, one person withdraws it and
//! another acknowledges a loosening withdrawal. No agent, admin or service
//! key cuts, publishes, withdraws or acknowledges (d4, d13). Every act reads
//! the chain head before the state it decides from (ADR-0097 d2; #539).

use serde_json::{Value, json};
use uuid::Uuid;

use oml_domain::name::{Name, NamedKind, Reference};
use oml_domain::release::{
    Gate, GateOutcome, GateRecord, Label, ReleaseMember, ReleaseRecord, ReleaseRefusal,
    ReleaseState, breaking_items, check_label, loosens_guardrail, manifest_digest, resolve_latest,
    sort_members,
};
use oml_domain::{MemoryStatus, Role, UsedBy, event_types};

use super::{App, commit_request, refuse_service, require_admissible};
use crate::ports::{
    AdmissionEnvelope, Clock, IdGen, JournalStore, MetadataFold, ScanOutcome, Scanner, Signer,
};
use crate::types::{AppError, Bearer, KeyRecord, MemoryRecord};

/// One release as its read answers it (ADR-0085 d12): the record, its
/// manifest, the members that dropped out since the cut (d1, O4), and the
/// gate records of ADR-0086 d6 as decision 1 of 2026-11-29 reads them.
#[derive(Debug, Clone, PartialEq)]
pub struct ReleaseView {
    pub record: ReleaseRecord,
    pub members: Vec<ReleaseMember>,
    /// The members no longer served at the cut's version: demoted, erased,
    /// or overlaid by an admin's retire or edit fix (d1, O4; B10 of
    /// 2026-11-30). A non-empty list reads
    /// `degraded`.
    pub degraded: Vec<Uuid>,
    pub gates: Value,
    /// `admin_fix` while an admin's re-point serves this release as its
    /// workspace's `latest` (ADR-0085 d13; ADR-0089 d7), else absent.
    pub latest_by: Option<oml_domain::release::LatestBy>,
    /// The notes, generated on read with each item's line diff (d10, d11);
    /// served by the release reads, absent elsewhere.
    pub notes: Option<super::release_notes::ReleaseNotes>,
}

/// The gate records as a release read serves them (ADR-0086 d6;
/// migrations 0083 and 0084): each gate's stored outcome, `pending` for a
/// gate not recorded yet, the server version that recorded the last, and
/// under `records` each record with what it rests on and its overrides.
pub(crate) fn stored_gates(stored: &[oml_domain::release::GateRecord]) -> Value {
    let mut v = json!({
        "scan": "pending",
        "review": "pending",
        "tests": "pending",
        "impact": "pending",
        "publish": "pending",
        "server_version": env!("CARGO_PKG_VERSION"),
        "records": [],
    });
    let mut records = Vec::new();
    for g in stored {
        v[g.gate.as_str()] = json!(g.outcome.as_str());
        v["server_version"] = json!(g.server_version);
        records.push(json!({
            "gate": g.gate.as_str(),
            "outcome": g.outcome.as_str(),
            "manifest_digest": g.manifest_digest,
            "detail": g.detail,
            "open": g.open_items(),
            "overrides": g.overrides.iter().map(oml_domain::release::GateOverride::to_json).collect::<Vec<_>>(),
        }));
    }
    v["records"] = Value::Array(records);
    v
}

fn refused(workspace_id: Uuid, reason: ReleaseRefusal, members: Vec<Uuid>) -> AppError {
    AppError::ReleaseRefused {
        workspace_id,
        reason,
        members,
    }
}

/// A guardrail's severity as a manifest member carries it.
fn severity_of(m: &MemoryRecord) -> Option<String> {
    m.guardrail.as_ref().map(|g| g.severity.as_str().to_owned())
}

pub(crate) fn member_of(m: &MemoryRecord) -> ReleaseMember {
    ReleaseMember {
        memory_id: m.memory_id,
        workspace_id: m.workspace_id,
        claim_key: m.claim_key.clone(),
        version: m.version,
        kind: m.kind,
        digest: m.body_digest.clone(),
        severity: severity_of(m),
    }
}

impl<J, S, C, I, Sc> App<J, S, C, I, Sc>
where
    J: JournalStore,
    S: Signer,
    C: Clock,
    I: IdGen,
    Sc: Scanner,
{
    /// The key a release act runs under (ADR-0085 d4, d9): a person's key
    /// (`used_by: person`) with reviewer on the node, counting as a person;
    /// an admin, agent or service key is `access.verb_ceiling`. Answers the
    /// key's person.
    async fn release_person(
        &self,
        caller: &super::Caller,
        workspace_id: Uuid,
        verb: &'static str,
    ) -> Result<Name, AppError> {
        self.release_key(caller, workspace_id, verb).await?;
        self.counted_person_of(&caller.key)
            .await?
            .ok_or(AppError::CountsAsNoPerson { act: "release" })
    }

    /// [`Self::release_person`]'s key and access checks alone.
    async fn release_key(
        &self,
        caller: &super::Caller,
        workspace_id: Uuid,
        verb: &'static str,
    ) -> Result<(), AppError> {
        let key = &caller.key;
        if key.role == Role::Admin || key.used_by != UsedBy::Person {
            return Err(AppError::VerbCeiling {
                role: key.role,
                verb,
            });
        }
        refuse_service(key, verb)?;
        require_admissible(key, Role::Reviewer, verb)?;
        self.require_access(caller, workspace_id, Role::Reviewer, verb)
            .await
    }

    /// The release `release_id` of `workspace_id`, else absent.
    async fn release_of(
        &self,
        tenant_id: Uuid,
        workspace_id: Uuid,
        release_id: Uuid,
    ) -> Result<ReleaseRecord, AppError> {
        self.journal
            .release(tenant_id, release_id)
            .await?
            .filter(|r| r.workspace_id == workspace_id)
            .ok_or(AppError::NotFound)
    }

    /// `POST /v2/workspaces/{w}/releases` (ADR-0085 d1, d3, d4, D3): cuts a
    /// candidate of the node's subtree, named by the id the server assigns,
    /// with no label. The manifest is every claim key's promoted tip in the
    /// subtree, retirements left out; its digest and the breaking items
    /// against the latest published release (d10), which the proposal
    /// confirms, are signed in `workspace.release_proposed`. Refused
    /// `workspace.release_refused`, journalling nothing: a user root or a
    /// node under one (`user_root`), a subtree that crosses an in-progress
    /// boundary (`crosses_in_progress`), a member an unconfirmed admin fix
    /// serves (`unconfirmed_fix`), a member whose only approving verdict is
    /// `same_user` (`same_user_only`), and a member that draws a veto or a
    /// hold on its re-scan under the current rules (`scan`, gate 1 of
    /// ADR-0086 d6).
    ///
    /// # Errors
    /// The refusals above, the caller's key and access, and the store's.
    pub async fn propose_release(
        &self,
        bearer: impl Into<Bearer<'_>>,
        workspace: Reference,
    ) -> Result<ReleaseView, AppError> {
        const VERB: &str = "propose_release";
        let caller = self.approval_caller(bearer.into(), VERB).await?;
        let tenant_id = caller.key.tenant_id;
        let workspace_id = self
            .resolve(&caller.key, NamedKind::Workspace, &workspace)
            .await?;
        self.release_key(&caller, workspace_id, VERB).await?;
        // The chain head before the subtree the cut is read from, so a
        // promotion or a fix landing between the two fails the chain check
        // (ADR-0097 d2; #539).
        let prev = self.head_event(tenant_id).await?;
        let node = self
            .journal
            .workspace(tenant_id, workspace_id)
            .await?
            .ok_or(AppError::NotFound)?;
        let ancestry = self
            .journal
            .workspace_ancestry(tenant_id, workspace_id)
            .await?
            .unwrap_or_default();
        if node.user().is_some() || ancestry.iter().any(|w| w.user_root) {
            return Err(refused(workspace_id, ReleaseRefusal::UserRoot, Vec::new()));
        }
        let person = self
            .counted_person_of(&caller.key)
            .await?
            .ok_or(AppError::CountsAsNoPerson { act: "release" })?;
        let roots = self.subtree_roots(tenant_id, workspace_id).await?;
        let top = roots.get(&workspace_id).copied().flatten();
        let crossing: Vec<Uuid> = roots
            .iter()
            .filter(|(_, root)| **root != top)
            .map(|(id, _)| *id)
            .collect();
        if !crossing.is_empty() {
            return Err(refused(
                workspace_id,
                ReleaseRefusal::CrossesInProgress,
                crossing,
            ));
        }
        let nodes: Vec<Uuid> = roots.keys().copied().collect();
        let served: Vec<MemoryRecord> = self
            .journal
            .export_versions(tenant_id, &nodes, &[])
            .await?
            .into_iter()
            .filter(|m| m.status == MemoryStatus::Promoted && m.is_tip)
            .collect();
        // An unconfirmed fix's effect is never cut into a release: a served
        // tip, a retirement's included, that an unconfirmed fix serves,
        // and a claim an unconfirmed fix took out of service, a demotion
        // with no earlier version leaving it no tip (ADR-0085 d1; the
        // operator's decision of 2026-11-14; review finding write-2).
        let mut unconfirmed: Vec<Uuid> = served
            .iter()
            .filter(|m| {
                m.approval
                    .as_ref()
                    .is_some_and(|a| a.fix.is_some() && a.confirmed() != Some(true))
            })
            .map(|m| m.memory_id)
            .collect();
        for fix in self.journal.fixes(tenant_id, true).await? {
            if !fix.act.claimless()
                && nodes.contains(&fix.workspace_id)
                && !unconfirmed.contains(&fix.target_id)
            {
                unconfirmed.push(fix.target_id);
            }
        }
        let tips: Vec<MemoryRecord> = served.into_iter().filter(|m| !m.retirement).collect();
        if !unconfirmed.is_empty() {
            return Err(refused(
                workspace_id,
                ReleaseRefusal::UnconfirmedFix,
                unconfirmed,
            ));
        }
        let same_user: Vec<Uuid> = tips
            .iter()
            .filter(|m| {
                m.approval
                    .as_ref()
                    .is_some_and(|a| a.same_user == Some(true))
            })
            .map(|m| m.memory_id)
            .collect();
        if !same_user.is_empty() {
            return Err(refused(
                workspace_id,
                ReleaseRefusal::SameUserOnly,
                same_user,
            ));
        }
        // Gate 1: a member scanned under older rules than the server's is
        // scanned again, and a veto or a hold refuses the cut, unless the
        // node's gate list leaves gate 1 out (ADR-0086 d6).
        let scan_on = self.gate_list(tenant_id, workspace_id).await?.gates.scan;
        let current = self.scanner.version();
        let flagged: Vec<Uuid> = tips
            .iter()
            .filter(|_| scan_on)
            .filter(|m| current.is_some() && m.scanned_under.as_deref() != current)
            .filter(|m| {
                !matches!(
                    self.scanner.scan(&AdmissionEnvelope {
                        tenant_id,
                        kind: m.kind.as_str(),
                        body: &m.body,
                    }),
                    ScanOutcome::Pass
                )
            })
            .map(|m| m.memory_id)
            .collect();
        if !flagged.is_empty() {
            return Err(refused(workspace_id, ReleaseRefusal::Scan, flagged));
        }
        let mut members: Vec<ReleaseMember> = tips.iter().map(member_of).collect();
        sort_members(&mut members);
        let baseline = match self
            .journal
            .latest_published(tenant_id, workspace_id)
            .await?
        {
            Some(latest) => {
                self.journal
                    .release_members(tenant_id, latest.release_id)
                    .await?
            }
            None => Vec::new(),
        };
        let breaking: Vec<Value> = breaking_items(&baseline, &members)
            .iter()
            .map(oml_domain::release::BreakingItem::to_json)
            .collect();
        let digest = manifest_digest(&members);
        let mut scan_gate = GateRecord::plain(
            Gate::Scan,
            &digest,
            if scan_on {
                GateOutcome::Passed
            } else {
                GateOutcome::Off
            },
        );
        if !scan_on {
            scan_gate.detail = json!({ "reason": "gate_list" });
        }
        let proposal_gates = vec![
            scan_gate,
            GateRecord::plain(Gate::Review, &digest, GateOutcome::Passed),
        ];
        let release_id = self.ids.new_id();
        let event = self.seal(
            prev.as_ref(),
            tenant_id,
            event_types::WORKSPACE_RELEASE_PROPOSED,
            &caller.key.principal,
            Some(caller.key.key_id),
            json!({
                "release_id": release_id.to_string(),
                "workspace_id": workspace_id.to_string(),
                "manifest_digest": digest,
                "members": members.len(),
                "breaking": breaking,
                "proposed_by_key_id": caller.key.key_id.to_string(),
                "proposer_person": person.as_str(),
                "gates": {
                    "scan": proposal_gates[0].outcome.as_str(),
                    "review": "passed",
                },
            }),
        )?;
        let record = ReleaseRecord {
            release_id,
            tenant_id,
            workspace_id,
            state: ReleaseState::Proposed,
            label: None,
            manifest_digest: digest,
            member_count: u32::try_from(members.len()).unwrap_or(u32::MAX),
            breaking,
            proposer_key_id: caller.key.key_id,
            proposer_person: Some(person),
            proposed_at: event.envelope.at.clone(),
            proposed_seq: event.envelope.seq,
            publisher_key_id: None,
            publisher_person: None,
            published_at: None,
            published_seq: None,
            withdrawn_by_key_id: None,
            withdrawn_by_person: None,
            withdrawn_at: None,
            withdraw_reason: None,
            loosens_guardrail: false,
            acknowledged_by_key_id: None,
            acknowledged_by_person: None,
            acknowledged_at: None,
        };
        self.commit(
            event,
            MetadataFold::ReleaseProposed(Box::new((
                record.clone(),
                members.clone(),
                proposal_gates.clone(),
            ))),
            None,
        )
        .await?;
        Ok(ReleaseView {
            record,
            members,
            degraded: Vec::new(),
            gates: stored_gates(&proposal_gates),
            latest_by: None,
            notes: None,
        })
    }

    /// `POST /v2/workspaces/{w}/releases/{id}/ratify {label}` (ADR-0085 d4,
    /// D3): a person other than the proposer's publishes the candidate and
    /// binds `label`, signed in `workspace.release_ratified` with the gate
    /// records of decision 1 of 2026-11-29. Refused
    /// `workspace.release_refused`: a release no longer `proposed`
    /// (`state`), a label that is not `MAJOR.MINOR.PATCH` (`label_invalid`)
    /// or not above the workspace's latest published one (`label_taken`),
    /// and one that keeps the major number for a candidate with a breaking
    /// item (`label_not_major`), the candidate staying `proposed` and the
    /// label unused. The proposer's own person is
    /// `review.ratifier_is_proposer`. The same commit writes the notes as
    /// the document `doc/releases/<label>`, authored by the server and
    /// promoted by this verdict, except in a frozen workspace; a held or
    /// approved claim at that key refuses the publish
    /// `release.notes_key_taken` (ADR-0085 O6; N4 to N6 of 2026-12-03).
    ///
    /// # Errors
    /// The refusals above, the caller's key and access, and the store's.
    pub async fn publish_release(
        &self,
        bearer: impl Into<Bearer<'_>>,
        workspace: Reference,
        release_id: Uuid,
        label: &str,
    ) -> Result<ReleaseView, AppError> {
        const VERB: &str = "publish_release";
        let caller = self.approval_caller(bearer.into(), VERB).await?;
        let tenant_id = caller.key.tenant_id;
        let workspace_id = self
            .resolve(&caller.key, NamedKind::Workspace, &workspace)
            .await?;
        let person = self.release_person(&caller, workspace_id, VERB).await?;
        let prev = self.head_event(tenant_id).await?;
        let mut record = self.release_of(tenant_id, workspace_id, release_id).await?;
        // The admin re-point this publish ends, read after the head, so the
        // fix it settles `superseded` is the one the store ends (d13).
        let ends_repoint = self
            .journal
            .release_pointer(tenant_id, workspace_id)
            .await?
            .and_then(|p| p.fix_id);
        if record.state != ReleaseState::Proposed {
            return Err(refused(workspace_id, ReleaseRefusal::State, Vec::new()));
        }
        super::relink::refuse_own_proposal(&caller.key, record.proposer_key_id)?;
        if record.proposer_person.as_ref() == Some(&person)
            || record.proposer_key_id == caller.key.key_id
        {
            return Err(AppError::RatifierSamePerson {
                issued_the_proposer: false,
            });
        }
        let parsed = Label::parse(label).map_err(|r| refused(workspace_id, r, Vec::new()))?;
        let bound = self
            .journal
            .releases(tenant_id, Some(workspace_id), None)
            .await?
            .iter()
            .filter_map(|r| r.label.as_deref().and_then(|l| Label::parse(l).ok()))
            .max();
        let published = self
            .journal
            .latest_published(tenant_id, workspace_id)
            .await?
            .and_then(|r| r.label.as_deref().and_then(|l| Label::parse(l).ok()));
        check_label(parsed, bound, published, !record.breaking.is_empty())
            .map_err(|r| refused(workspace_id, r, Vec::new()))?;
        let label = parsed.to_string();
        // The notes document's version, read after the head: none in a
        // frozen workspace, and a key a claim already holds refuses the
        // publish (ADR-0085 O6; N4, N5 of 2026-12-03).
        let notes_version = self
            .notes_document_version(
                tenant_id,
                workspace_id,
                &super::release_notes::notes_claim_key(&label),
            )
            .await?;
        // Gate 5: every gate the node's list applies is cleared for the
        // digest, gate 4 computed now under this key when no ratifier's
        // report is recorded (ADR-0086 d6).
        let (writes, open) = self.publish_gates(&caller, &record).await?;
        if !open.is_empty() {
            return Err(AppError::GatesNotCleared {
                workspace_id,
                gates: open,
            });
        }
        let mut all_gates = self.journal.release_gates(tenant_id, release_id).await?;
        for w in &writes {
            match all_gates.iter_mut().find(|g| g.gate == w.gate) {
                Some(slot) => *slot = w.clone(),
                None => all_gates.push(w.clone()),
            }
        }
        let gates = stored_gates(&all_gates);
        let mut gate_summary = gates.clone();
        if let Some(obj) = gate_summary.as_object_mut() {
            obj.remove("records");
        }
        let event = self.seal(
            prev.as_ref(),
            tenant_id,
            event_types::WORKSPACE_RELEASE_RATIFIED,
            &caller.key.principal,
            Some(caller.key.key_id),
            json!({
                "release_id": release_id.to_string(),
                "workspace_id": workspace_id.to_string(),
                "label": label,
                "manifest_digest": record.manifest_digest,
                "ratified_by_key_id": caller.key.key_id.to_string(),
                "publisher_person": person.as_str(),
                "gates": gate_summary,
                "ends_repoint": ends_repoint.map(|id| id.to_string()),
            }),
        )?;
        record.state = ReleaseState::Published;
        record.label = Some(label.clone());
        record.publisher_key_id = Some(caller.key.key_id);
        record.publisher_person = Some(person.clone());
        record.published_at = Some(event.envelope.at.clone());
        record.published_seq = Some(event.envelope.seq);
        // The notes document rides the publish's own commit, authored by
        // the server and promoted by this verdict (ADR-0085 O6, A8; #551).
        let notes = match notes_version {
            Some(version) => {
                self.notes_document_links(&caller.key, &record, version, &event)
                    .await?
            }
            None => Vec::new(),
        };
        let mut links = vec![commit_request(
            event,
            MetadataFold::ReleaseRatified {
                release_id,
                label,
                publisher_key_id: caller.key.key_id,
                publisher_person: Some(person),
                ends_repoint,
                gates: writes,
            },
            None,
        )];
        links.extend(notes);
        self.commit_requests(links).await?;
        let members = self.journal.release_members(tenant_id, release_id).await?;
        Ok(ReleaseView {
            record,
            members,
            degraded: Vec::new(),
            gates,
            latest_by: None,
            notes: None,
        })
    }

    /// `POST /v2/workspaces/{w}/releases/{id}/withdraw {reason}` (ADR-0085
    /// d9): one person's reviewer key withdraws a published release, which
    /// keeps its label and stays listed; `latest` readers read the previous
    /// published release on their next request. `loosens_guardrail` is set
    /// when the previous release lacks a guardrail or a skill this one
    /// holds, or holds a guardrail at a lower severity, and then
    /// `oml_release_withdrawals_total{loosens_guardrail="true"}` rises and
    /// the doctor alerts until another person acknowledges it. A release
    /// that is not `published` is `workspace.release_refused`, `state`.
    ///
    /// # Errors
    /// The refusal above, a reason the scan vetoes, the caller's key and
    /// access, and the store's.
    pub async fn withdraw_release(
        &self,
        bearer: impl Into<Bearer<'_>>,
        workspace: Reference,
        release_id: Uuid,
        reason: Option<&str>,
    ) -> Result<ReleaseRecord, AppError> {
        const VERB: &str = "withdraw_release";
        let caller = self.key_act_caller(bearer.into(), VERB).await?;
        let tenant_id = caller.key.tenant_id;
        let workspace_id = self
            .resolve(&caller.key, NamedKind::Workspace, &workspace)
            .await?;
        let person = self.release_person(&caller, workspace_id, VERB).await?;
        if let Some(reason) = reason {
            self.scan_veto_only(tenant_id, "reason", reason)?;
        }
        let prev = self.head_event(tenant_id).await?;
        let mut record = self.release_of(tenant_id, workspace_id, release_id).await?;
        if record.state != ReleaseState::Published {
            return Err(refused(workspace_id, ReleaseRefusal::State, Vec::new()));
        }
        let loosens = self.withdrawal_loosens(tenant_id, &record).await?;
        let event = self.seal(
            prev.as_ref(),
            tenant_id,
            event_types::WORKSPACE_RELEASE_WITHDRAWN,
            &caller.key.principal,
            Some(caller.key.key_id),
            json!({
                "release_id": release_id.to_string(),
                "workspace_id": workspace_id.to_string(),
                "reason": reason,
                "loosens_guardrail": loosens,
                "withdrawn_by_key_id": caller.key.key_id.to_string(),
                "withdrawn_by_person": person.as_str(),
            }),
        )?;
        record.state = ReleaseState::Withdrawn;
        record.withdrawn_by_key_id = Some(caller.key.key_id);
        record.withdrawn_by_person = Some(person.clone());
        record.withdrawn_at = Some(event.envelope.at.clone());
        record.withdraw_reason = reason.map(str::to_owned);
        record.loosens_guardrail = loosens;
        self.commit(
            event,
            MetadataFold::ReleaseWithdrawn {
                release_id,
                by_key_id: caller.key.key_id,
                by_person: Some(person),
                reason: reason.map(str::to_owned),
                loosens_guardrail: loosens,
            },
            None,
        )
        .await?;
        self.observer.release_withdrawn(loosens);
        Ok(record)
    }

    /// Whether withdrawing `record` loosens what binds a `latest` reader of
    /// its workspace (ADR-0085 d9): the release `latest` then resolves to
    /// against this one.
    pub(crate) async fn withdrawal_loosens(
        &self,
        tenant_id: Uuid,
        record: &ReleaseRecord,
    ) -> Result<bool, AppError> {
        let chain: Vec<Uuid> = self
            .journal
            .workspace_ancestry(tenant_id, record.workspace_id)
            .await?
            .unwrap_or_default()
            .iter()
            .map(|w| w.workspace_id)
            .collect();
        let mut others = Vec::new();
        let mut pointers = Vec::new();
        for w in &chain {
            others.extend(
                self.journal
                    .releases(tenant_id, Some(*w), Some(ReleaseState::Published))
                    .await?
                    .into_iter()
                    .filter(|r| r.release_id != record.release_id),
            );
            if let Some(p) = self.journal.release_pointer(tenant_id, *w).await?
                && p.release_id != record.release_id
            {
                pointers.push(p);
            }
        }
        let withdrawn = self
            .journal
            .release_members(tenant_id, record.release_id)
            .await?;
        let previous = match resolve_latest(&others, &pointers) {
            Some(r) => {
                self.journal
                    .release_members(tenant_id, r.release_id)
                    .await?
            }
            None => Vec::new(),
        };
        Ok(loosens_guardrail(&withdrawn, &previous))
    }

    /// `POST /v2/workspaces/{w}/releases/{id}/acknowledge` (ADR-0085 d9): a
    /// person other than the one who withdrew the release acknowledges a
    /// loosening withdrawal, journalled as
    /// `workspace.release_withdrawal_acknowledged`, and the doctor alert
    /// ends. Refused: a release with no loosening withdrawal waiting
    /// (`workspace.release_refused`, `state`), and the withdrawer's own
    /// person (`review.ratifier_is_proposer`).
    ///
    /// # Errors
    /// The refusals above, the caller's key and access, and the store's.
    pub async fn acknowledge_release_withdrawal(
        &self,
        bearer: impl Into<Bearer<'_>>,
        workspace: Reference,
        release_id: Uuid,
    ) -> Result<ReleaseRecord, AppError> {
        const VERB: &str = "acknowledge_release_withdrawal";
        let caller = self.approval_caller(bearer.into(), VERB).await?;
        let tenant_id = caller.key.tenant_id;
        let workspace_id = self
            .resolve(&caller.key, NamedKind::Workspace, &workspace)
            .await?;
        let person = self.release_person(&caller, workspace_id, VERB).await?;
        let prev = self.head_event(tenant_id).await?;
        let mut record = self.release_of(tenant_id, workspace_id, release_id).await?;
        if !record.awaits_acknowledgement() {
            return Err(refused(workspace_id, ReleaseRefusal::State, Vec::new()));
        }
        if record.withdrawn_by_person.as_ref() == Some(&person) {
            return Err(AppError::RatifierSamePerson {
                issued_the_proposer: false,
            });
        }
        let event = self.seal(
            prev.as_ref(),
            tenant_id,
            event_types::WORKSPACE_RELEASE_WITHDRAWAL_ACKNOWLEDGED,
            &caller.key.principal,
            Some(caller.key.key_id),
            json!({
                "release_id": release_id.to_string(),
                "workspace_id": workspace_id.to_string(),
                "acknowledged_by_key_id": caller.key.key_id.to_string(),
                "acknowledged_by_person": person.as_str(),
            }),
        )?;
        record.acknowledged_by_key_id = Some(caller.key.key_id);
        record.acknowledged_by_person = Some(person.clone());
        record.acknowledged_at = Some(event.envelope.at.clone());
        self.commit(
            event,
            MetadataFold::ReleaseAcknowledged {
                release_id,
                by_key_id: caller.key.key_id,
                by_person: Some(person),
            },
            None,
        )
        .await?;
        Ok(record)
    }

    /// Whether `key` reads candidates (D3): a person's key and a service
    /// key do, under staging rules; an agent key reads published and
    /// withdrawn releases alone, and so does a key linked to a disabled
    /// person (R7; N14 of 2026-12-04).
    fn reads_candidates(key: &KeyRecord) -> bool {
        matches!(key.used_by, UsedBy::Person | UsedBy::Service) && !key.linked_person_disabled
    }

    /// `GET /v2/workspaces/{w}/releases[?state=]` (ADR-0085 d12): the node's
    /// releases, oldest proposal first, to a key that reads the node; an
    /// agent key is never listed a candidate or a refused one (D3).
    ///
    /// # Errors
    /// The caller's key and access, and the store's.
    pub async fn list_releases(
        &self,
        bearer: impl Into<Bearer<'_>>,
        workspace: Reference,
        state: Option<ReleaseState>,
    ) -> Result<Vec<ReleaseRecord>, AppError> {
        const VERB: &str = "list_releases";
        let caller = self.authenticate_bearer(bearer.into()).await?;
        let workspace_id = self
            .resolve(&caller.key, NamedKind::Workspace, &workspace)
            .await?;
        self.require_access(&caller, workspace_id, Role::Reader, VERB)
            .await?;
        let candidates = Self::reads_candidates(&caller.key);
        Ok(self
            .journal
            .releases(caller.key.tenant_id, Some(workspace_id), state)
            .await?
            .into_iter()
            .filter(|r| {
                candidates || matches!(r.state, ReleaseState::Published | ReleaseState::Withdrawn)
            })
            .collect())
    }

    /// The id of the published or withdrawn release `label` names on the
    /// node, under the caller's read of it: the release an act on a
    /// published release addresses by its label (openapi `ReleaseRef`; D3;
    /// review finding write-6).
    ///
    /// # Errors
    /// A label the node does not hold (absent), the caller's key and
    /// access, and the store's.
    pub async fn release_by_label(
        &self,
        bearer: impl Into<Bearer<'_>>,
        workspace: Reference,
        label: &str,
    ) -> Result<Uuid, AppError> {
        let caller = self.authenticate_bearer(bearer.into()).await?;
        let tenant_id = caller.key.tenant_id;
        let workspace_id = self
            .resolve(&caller.key, NamedKind::Workspace, &workspace)
            .await?;
        self.require_access(&caller, workspace_id, Role::Reader, "read_release")
            .await?;
        self.journal
            .releases(tenant_id, Some(workspace_id), None)
            .await?
            .into_iter()
            .find(|r| {
                r.label.as_deref() == Some(label)
                    && matches!(r.state, ReleaseState::Published | ReleaseState::Withdrawn)
            })
            .map(|r| r.release_id)
            .ok_or(AppError::NotFound)
    }

    /// `GET /v2/workspaces/{w}/releases/{id or label}` (ADR-0085 d12, D3):
    /// one release with its manifest, the members that dropped out since the
    /// cut and its gate records.
    ///
    /// # Errors
    /// An id or label the node does not hold, a candidate to an agent key
    /// (absent), a candidate to a key linked to a disabled person
    /// (`request.validation`, `person_disabled`; N14), the caller's key and
    /// access, and the store's.
    pub async fn read_release(
        &self,
        bearer: impl Into<Bearer<'_>>,
        workspace: Reference,
        release: &str,
    ) -> Result<ReleaseView, AppError> {
        const VERB: &str = "read_release";
        let caller = self.authenticate_bearer(bearer.into()).await?;
        let tenant_id = caller.key.tenant_id;
        let workspace_id = self
            .resolve(&caller.key, NamedKind::Workspace, &workspace)
            .await?;
        self.require_access(&caller, workspace_id, Role::Reader, VERB)
            .await?;
        let record = match Uuid::parse_str(release) {
            Ok(id) => self.release_of(tenant_id, workspace_id, id).await?,
            Err(_) => self
                .journal
                .releases(tenant_id, Some(workspace_id), None)
                .await?
                .into_iter()
                .find(|r| r.label.as_deref() == Some(release))
                .ok_or(AppError::NotFound)?,
        };
        if !matches!(
            record.state,
            ReleaseState::Published | ReleaseState::Withdrawn
        ) {
            if !matches!(caller.key.used_by, UsedBy::Person | UsedBy::Service) {
                return Err(AppError::NotFound);
            }
            refuse_disabled_candidate(&caller.key, "release")?;
        }
        let notes = self.notes_of(&record).await?;
        let mut view = self.release_view(record).await?;
        view.notes = Some(notes);
        Ok(view)
    }

    /// A release with its manifest, degraded members and gate records.
    pub(crate) async fn release_view(
        &self,
        record: ReleaseRecord,
    ) -> Result<ReleaseView, AppError> {
        let tenant_id = record.tenant_id;
        let members = self
            .journal
            .release_members(tenant_id, record.release_id)
            .await?;
        let mut degraded = Vec::new();
        for m in &members {
            let served = match self.journal.memory(tenant_id, m.memory_id).await? {
                Some(row) => row.status == MemoryStatus::Promoted,
                None => false,
            };
            if !served || self.admin_overlaid(tenant_id, m).await? {
                degraded.push(m.memory_id);
            }
        }
        let gates = stored_gates(
            &self
                .journal
                .release_gates(tenant_id, record.release_id)
                .await?,
        );
        let latest_by = self
            .journal
            .release_pointer(tenant_id, record.workspace_id)
            .await?
            .filter(|p| p.release_id == record.release_id)
            .map(|p| p.latest_by);
        Ok(ReleaseView {
            record,
            members,
            degraded,
            gates,
            latest_by,
            notes: None,
        })
    }

    /// Whether an admin's fix overlays the member (O4; ADR-0089 d5; B10 of
    /// 2026-11-30): the claim's tip is a later version a fix served, a
    /// retirement or an edit. A reviewed retirement or supersession waits
    /// for the next cut and does not count.
    async fn admin_overlaid(&self, tenant_id: Uuid, m: &ReleaseMember) -> Result<bool, AppError> {
        Ok(self
            .journal
            .claim_tip(tenant_id, m.workspace_id, &m.claim_key)
            .await?
            .is_some_and(|tip| {
                tip.memory_id != m.memory_id
                    && tip.approval.as_ref().is_some_and(|a| a.fix.is_some())
            }))
    }
}

/// A key linked to a disabled person reads published and withdrawn
/// releases alone, so a candidate's read, its impact report or a test run
/// against it is refused naming `person_disabled` on `field` (ADR-0085 R7;
/// N14 of 2026-12-04; review finding read-2).
pub(crate) fn refuse_disabled_candidate(
    key: &KeyRecord,
    field: &'static str,
) -> Result<(), AppError> {
    if key.linked_person_disabled {
        return Err(AppError::AdminField {
            field,
            message: "person_disabled: a key linked to a disabled person reads published and withdrawn releases alone, never a candidate".to_owned(),
        });
    }
    Ok(())
}
